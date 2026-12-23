use super::*;
use crate::ui::DARK;
// Tests draw in the default dark theme (GUI33).
const FRAME_ON: u32 = DARK.frame_on;
const BAR_ON: u32 = DARK.bar_on;
const FRAME: u32 = DARK.frame;
const IDLE_BAR: u32 = DARK.idle_bar;
const DESK_TOP: u32 = DARK.desk_top;
const DESK_BOTTOM: u32 = DARK.desk_bottom;
const PANEL_BG: u32 = DARK.panel_bg;
const CLOSE_HOT: u32 = DARK.close_hot;
const BUTTON_HOT: u32 = DARK.button_hot;
use alloc::vec;

fn switch(d: &mut Desk, mods: u32) {
    d.scan(0x38);
    d.key(9, mods);
    d.scan(0xB8);
}

fn desk() -> Desk {
    Desk::new(640, 480, 1)
}

/// GUI45: the picture lies behind the windows at every scale, a partial redraw equals a full one,
/// and high contrast and a screen of another size keep the gradient.
#[test]
fn gui45_wallpaper_behind_the_windows() {
    for (w, h, k) in [(640, 480, 1), (1281, 961, 2)] {
        let picture = wallpaper::render(w, h).unwrap();
        let draw = |d: &mut Desk, px: &mut Vec<u32>| {
            let mut s = Surface::new(w, h, w, true, px).unwrap();
            d.compose(&mut s);
            [(w - 1, 0), (w - 1, h / 2)].map(|(x, y)| s.get(x, y))
        };
        let mut d = Desk::new(w, h, k);
        let mut px = vec![0; w * h];
        assert_eq!(draw(&mut d, &mut px)[0], DESK_TOP);
        assert!(d.set_wallpaper(w, h));
        let want = [picture[w - 1], picture[h / 2 * w + w - 1]];
        assert_eq!(draw(&mut d, &mut px), want);
        // The pointer's old place is drawn again from the picture.
        for to in [(40, 40), (90, 70)] {
            d.pointer(to.0, to.1, 0);
            draw(&mut d, &mut px);
        }
        let mut full = vec![0; w * h];
        d.damage((0, 0, d.w, d.h));
        draw(&mut d, &mut full);
        assert!(px == full, "scale {k}");

        ui::set_theme(ui::Theme::Contrast, ui::Accent::Blue);
        d.damage((0, 0, d.w, d.h));
        assert_eq!(draw(&mut d, &mut px), [0, 0]);
        ui::set_theme(ui::Theme::Dark, ui::Accent::Blue);
        assert!(d.set_wallpaper(w - 1, h));
        assert_eq!(draw(&mut d, &mut px)[0], DESK_TOP);
        assert!(!d.set_wallpaper(0, h));
    }
}

#[test]
fn gui34_high_scale_controls() {
    assert_eq!(display::ui_scale(2560, 1600), 3);
    for k in 3..=display::MAX_SCALE {
        let mut d = Desk::new(2560, 1600, k);
        let mut pixels = vec![0; 256 * 256];
        let mut s = Surface::new(256, 256, 256, true, &mut pixels).unwrap();
        let blank = s.hash();
        for symbol in [
            icons::Symbol::Close,
            icons::Symbol::Agent,
            icons::Symbol::Network,
        ] {
            s.fill(0, 0, 256, 256, 0);
            d.symbol(&mut s, symbol, 0, 0, 0xffffff);
            assert_ne!(blank, s.hash());
        }
        s.fill(0, 0, 256, 256, 0);
        d.launcher(&mut s, 0, 0);
        assert_ne!(blank, s.hash());
        let icons = (0..crate::app::APP_DIRS)
            .map(|i| {
                (
                    alloc::format!("App{i}").into_bytes(),
                    crate::app::Icon::new(vec![255; crate::app::ICON_BYTES]).unwrap(),
                )
            })
            .collect();
        d.set_icons(icons);
        for side in [16, 32] {
            s.fill(0, 0, 256, 256, 0);
            assert!(d.app_icon(&mut s, b"App63", 0, 0, side));
            assert_eq!(s.get(side * k - 1, side * k - 1), 0xffffff);
        }
    }
}

#[test]
fn gui34_action_identity() {
    let mut d = desk();
    d.set_apps(vec![b"Power".to_vec()], false);
    let targets: Vec<_> = d
        .drawer
        .shown()
        .enumerate()
        .filter(|(_, label)| *label == b"Power")
        .map(|(i, _)| d.drawer.icon_target(i))
        .collect();
    assert_eq!(targets, [Some(&b"Power"[..]), None]);
}

#[test]
fn gui34_catalogue_refresh_repaints_existing_windows() {
    use crate::app::Icon;
    let editor_icon = || Icon::new(include_bytes!("Edit.raw").to_vec()).unwrap();
    for k in [1, 2, 3] {
        let (w, h) = (640 * k, 480 * k);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut d = Desk::new(w, h, k);
        let a = d.create(1, 220, 80).unwrap();
        d.set_app(a, b"Edit");
        let mut frame = |d: &mut Desk| {
            d.compose(&mut s).unwrap();
            s.hash()
        };
        let legacy = frame(&mut d);
        d.set_icons(vec![(b"Edit".to_vec(), editor_icon())]);
        let editor = frame(&mut d);
        assert_ne!(editor, legacy);
        d.set_icons(vec![(
            b"Edit".to_vec(),
            Icon::new(include_bytes!("Files.raw").to_vec()).unwrap(),
        )]);
        let files = frame(&mut d);
        assert_ne!(files, editor);
        assert_ne!(files, legacy);
        d.set_icons(Vec::new());
        assert_eq!(frame(&mut d), legacy);
        d.set_icons(vec![(b"Edit".to_vec(), editor_icon())]);
        assert_eq!(frame(&mut d), editor);
        d.app_removed(b"Edit");
        assert_eq!(frame(&mut d), legacy);
    }
}

#[test]
fn gui22_workspace_keys_and_panel() {
    let mut d = desk();
    d.act(Act::SendTo(2));
    assert_eq!((d.workspace, d.focus()), (1, None));
    let a = d.create(1, 100, 60).unwrap();
    let b = d.create(2, 100, 60).unwrap();
    events(&mut d, b);
    for n in [0, 1, 5] {
        d.act(Act::SendTo(n));
        d.act(Act::Workspace(n));
    }
    assert!(events(&mut d, b).is_empty());
    assert_eq!(d.focus(), Some(b));
    for byte in [0xe0, 0x5b, 0x2a, 0x03, 0x83, 0xaa, 0xe0, 0xdb] {
        d.scan(byte);
    }
    assert_eq!(d.tasks(), [(a, 1)]);
    assert_eq!(d.focus(), Some(a));
    assert_eq!(events(&mut d, b), [Event::Focus(false)]);
    switch(&mut d, ALT);
    assert_eq!(d.focus(), Some(a));
    for n in [2, 3, 4, 1] {
        let x = d.workspace_button(n).parts().0 + 10;
        d.pointer(x - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.workspace, n);
        assert_eq!(
            d.focus(),
            match n {
                1 => Some(a),
                2 => Some(b),
                _ => None,
            }
        );
    }
    let mut keys = Bindings::default();
    assert_eq!(
        keys.set(row(b"close"), Some((SUPER | SHIFT, 0x34))),
        Err(E_EXIST)
    );
    keys.set(row(b"workspace2"), Some((SUPER, 0x78))).unwrap();
    d.keys = Bindings::load(&keys.encode());
    d.key(0x32, SUPER);
    assert_eq!(d.workspace, 1);
    d.key(0x78, SUPER);
    assert_eq!(d.focus(), Some(b));
}

#[test]
fn gui22_upgrade_preserves_saved_keys() {
    let close = row(b"close");
    let second = row(b"workspace2");
    let key = (SUPER, 0x32);
    let file = b"key.close=Super+2\n";
    let mut b = Bindings::load(file);
    assert_eq!(b.action(key.0, key.1), Some(close));
    assert_eq!(
        Bindings::text(second, b.key(second)),
        b"key.workspace2=Unbound\n"
    );
    assert_eq!(b.encode(), file);
    assert_eq!(b.set(second, None), Err(E_EXIST));
    let mut freed = b.clone();
    freed.set(close, None).unwrap();
    assert_eq!(freed, Bindings::default());
    b.set(second, Some((SUPER, 0x78))).unwrap();
    assert_eq!(Bindings::load(&b.encode()), b);
    assert_eq!(b.action(SUPER, 0x78), Some(second));
    assert_eq!(Bindings::load(b"").action(key.0, key.1), Some(second));
}

#[test]
fn gui22_partial_workspace_swap_keeps_defaults() {
    for partial in [
        &b"key.workspace1=Super+2\nkey.workspace2=Super+1"[..],
        b"key.workspace2=Super+1\n",
    ] {
        assert_eq!(Bindings::load(partial), Bindings::default());
    }
    let swap = b"key.workspace1=Super+2\nkey.workspace2=Super+1\n";
    let keys = Bindings::load(swap);
    assert_eq!(keys.encode(), swap);
    assert_eq!(keys.action(SUPER, 0x31), Some(row(b"workspace2")));
    assert_eq!(keys.action(SUPER, 0x32), Some(row(b"workspace1")));
}

#[test]
fn gui22_remapped_escape_cancels_preview() {
    let (mut d, a) = one_window();
    let b = d.create(2, 100, 50).unwrap();
    d.minimise(b);
    d.keys = Bindings::load(b"key.workspace2=Alt+Esc\n");
    for byte in [0x38, 0x0f, 0x8f] {
        d.scan(byte);
    }
    assert_eq!(d.switching, Some(b));
    d.scan(0x01);
    assert_eq!(d.switching, None);
    for byte in [0x01, 0x81, 0xb8] {
        d.scan(byte);
    }
    assert_eq!((d.workspace, d.focus()), (1, Some(a)));
    assert!(d.window(b).unwrap().minimised());
    for byte in [0x38, 0x01, 0x81, 0xb8] {
        d.scan(byte);
    }
    assert_eq!((d.workspace, d.focus()), (2, None));
}

#[test]
fn gui22_suppressed_repeat_keeps_other_usb_accent() {
    let (mut d, a) = one_window();
    d.set_input(Layout::De, 100);
    // Hold the digit of Super+1 after releasing Super on the first keyboard.
    for byte in [0xe0, 0x5b, 0x02, 0xe0, 0xdb] {
        d.usb_scan_from(1, byte);
    }
    for byte in [0x29, 0xa9] {
        d.usb_scan_from(2, byte);
    }
    d.usb_scan_from(1, 0x02);
    d.usb_scan_from(1, 0x82);
    for byte in [0x1e, 0x1e, 0x9e] {
        d.usb_scan_from(2, byte);
    }
    assert_eq!(
        events(&mut d, a),
        [b'^', b'a', b'a'].map(|c| Event::Key {
            code: u32::from(c),
            mods: 0
        })
    );
}

#[test]
fn gui22_suppressed_arrow_consumes_its_prefix() {
    let (mut d, a) = one_window();
    d.keys = Bindings::load(b"key.move_up=Alt+X\nkey.workspace1=Alt+Up\n");
    assert_eq!(d.keys.action(ALT, K_UP), Some(row(b"workspace1")));
    for byte in [0x38, 0xe0, 0x48, 0xb8, 0xe0, 0x48, 0x1e, 0x9e, 0xe0, 0xc8] {
        d.scan(byte);
    }
    assert_eq!(
        events(&mut d, a),
        [Event::Key {
            code: 0x61,
            mods: 0
        }]
    );
}

#[test]
fn gui22_once_per_press() {
    for usb in [false, true] {
        for remap in [false, true] {
            let mut d = desk();
            let a = d.create(1, 100, 60).unwrap();
            d.create(2, 100, 60).unwrap();
            let make = if remap {
                d.keys.set(row(b"send_to2"), Some((SUPER, 0x78))).unwrap();
                0x2d
            } else {
                d.scan(0x2a);
                0x03
            };
            d.scan(0xe0);
            d.scan(0x5b);
            let press = |d: &mut Desk, b| {
                if usb {
                    d.usb_scan_from(9, b)
                } else {
                    d.scan(b)
                }
            };
            press(&mut d, make);
            press(&mut d, make);
            assert_eq!(d.focus(), Some(a), "usb={usb}, remap={remap}");
            press(&mut d, make | 0x80);
            press(&mut d, make);
            assert_eq!(d.focus(), None);
        }
    }
}

#[test]
fn gui22_switch_holds_are_per_keyboard() {
    let mut d = desk();
    d.scan(0xe0);
    d.scan(0x5b);
    d.usb_scan_from(7, 3);
    assert_eq!(d.workspace, 2);
    d.act(Act::Workspace(1));
    d.usb_scan_from(7, 3);
    assert_eq!(d.workspace, 1);
    d.usb_scan_from(8, 3);
    assert_eq!(d.workspace, 2);
    d.act(Act::Workspace(1));
    d.usb_scan_from(8, 0x83);
    d.usb_scan_from(7, 3);
    assert_eq!(d.workspace, 1);
    d.usb_detach(7, &[]);
    d.usb_scan_from(7, 3);
    assert_eq!(d.workspace, 2);
    d.scan(2);
    assert_eq!(d.workspace, 1);
    d.scan(0xff);
    d.act(Act::Workspace(2));
    for b in [0xe0, 0x5b, 2] {
        d.scan(b);
    }
    assert_eq!(d.workspace, 1);
}

#[test]
fn gui22_switch_releases_grab_and_forgets_closed_focus() {
    let (mut d, a) = one_window();
    d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
    d.act(Act::Workspace(2));
    assert_eq!(
        events(&mut d, a),
        [
            pointer_at_row_six(7, 1),
            pointer_at_row_six(7, 0),
            Event::Focus(false)
        ]
    );
    d.pointer(0, 0, 0);
    d.close(a);
    let reused = d.create(1, 100, 50).unwrap();
    assert_eq!(a, reused);
    d.act(Act::Workspace(1));
    assert_eq!(d.focus(), None);
    d.act(Act::Workspace(2));
    assert_eq!(d.focus(), Some(reused));
}

#[test]
fn gui22_shifted_glyph_wins_over_digit_alias() {
    let mut d = desk();
    let a = d.create(1, 100, 60).unwrap();
    d.keys = Bindings::load(b"key.close=Super+Shift+!\n");
    events(&mut d, a);
    for b in [0xe0, 0x5b, 0x2a, 0x02, 0x82] {
        d.scan(b);
    }
    assert_eq!(events(&mut d, a), [Event::Close]);
    d.keys = Bindings::load(b"key.send_to1=Super+X\n");
    for b in [0x02, 0x02, 0x82] {
        d.scan(b);
    }
    assert_eq!(
        events(&mut d, a),
        [Event::Key {
            code: 0x21,
            mods: SUPER | SHIFT
        }; 2]
    );
    d.set_input(Layout::Uk, 100);
    d.scan(0x04); // UK Shift+3 has no ASCII glyph.
    assert_eq!(d.focus(), None);
    d.key(0x33, SUPER);
    assert_eq!(d.focus(), Some(a));
}

#[test]
fn gui22_transients_and_hidden_damage() {
    for scale in [1, 2] {
        let (w, h) = (640 * scale, 480 * scale);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut d = Desk::new(w, h, scale);
        let p = d.create(1, 160, 80).unwrap();
        put(&mut d, p, 20, 20);
        d.key(0x34, SUPER | SHIFT);
        let a = d.create(2, 100, 60).unwrap();
        d.compose(&mut s);
        let c = d.create_child(1, p, WS_MODAL, [20, 10, 80, 40]).unwrap();
        assert_eq!(d.focus(), Some(a));
        d.set_title(p, b"Hidden").unwrap();
        d.draw(p, (0, 0, 1, 1), &[0x123456]).unwrap();
        assert_eq!(d.compose(&mut s), None);
        d.pointer(23 - d.ptr.0, 44 - d.ptr.1, 0);
        assert_eq!(d.hit(), None);
        d.pointer(300, 200, 0);
        d.key(0x34, SUPER);
        assert_eq!(d.focus(), Some(c));
        d.compose(&mut s);
        assert_eq!(s.get(23 * scale, 44 * scale), 0x123456);
        d.key(0x32, SUPER | SHIFT);
        assert_eq!((d.focus(), d.tasks()), (None, vec![]));
        d.key(9, ALT);
        assert_eq!(d.preview(), None);
        d.key(0x32, SUPER);
        assert_eq!(d.tasks(), [(p, 1)]);
        assert_eq!(d.focus(), Some(c));
        events(&mut d, c);
        d.key(0x77, SUPER);
        assert_eq!(events(&mut d, c), [Event::Close]);
        d.close(c);
        assert_eq!(d.focus(), Some(p));
        d.key(0x31, SUPER);
        d.close(p);
        assert_eq!(d.focus(), Some(a));
        d.key(0x32, SUPER);
        assert_eq!(d.focus(), None);
    }
}

/// Puts the window of `slot` at `(x, y)`, where the tests below expect it.
fn put(d: &mut Desk, slot: usize, x: i64, y: i64) {
    let w = d.wins[slot].as_mut().unwrap();
    (w.x, w.y) = (x, y);
    d.damage((0, 0, d.w, d.h));
}

#[test]
fn new_windows_are_centred_and_cascade() {
    let mut d = desk();
    let a = d.create(1, 200, 100).unwrap();
    let w = d.window(a).unwrap();
    // 206 by 127 in 640 by 452 above the panel.
    assert_eq!((w.x, w.y), ((640 - 206) / 2, (480 - PANEL - 127) / 2));
    let b = d.create(1, 200, 100).unwrap();
    assert_eq!(d.window(b).unwrap().x, (640 - 206) / 2 + 24);
    let c = d.create(1, 1000, 1000).unwrap();
    assert_eq!((d.window(c).unwrap().x, d.window(c).unwrap().y), (8, 8));
}

#[test]
fn cascade_respects_the_work_area_only_when_the_frame_fits() {
    let mut d = Desk::new(1920, 1080, 2);
    for _ in 0..7 {
        let slot = d.create(1, 20, 20).unwrap();
        d.close(slot);
    }
    let slot = d.create(1, 760, 420).unwrap();
    assert_eq!(d.window(slot).unwrap().outer(), (194, 65, 766, 447));
    d.close(slot);
    for (w, h, x, y) in [(954, 485, 0, 0), (953, 484, 1, 1), (955, 485, 48, 48)] {
        let slot = d.create(1, w, h).unwrap();
        let win = d.window(slot).unwrap();
        assert_eq!((win.x, win.y), (x, y));
        d.close(slot);
    }
}

fn events(d: &mut Desk, slot: usize) -> Vec<Event> {
    core::iter::from_fn(|| d.event(slot)).collect()
}

#[test]
fn pending_wakes_a_waiter() {
    let mut d = desk();
    let a = d.create(1, 100, 50).unwrap();
    assert!(d.pending(a)); // its focus event
    events(&mut d, a);
    assert!(!d.pending(a));
    d.key(u32::from(b'x'), 0);
    assert!(d.pending(a));
    events(&mut d, a);
    assert!(!d.pending(a));
    d.close(a);
    assert!(d.pending(a)); // no window: the wait ends, `event` says why
    assert!(d.pending(99));
}

#[test]
fn create_limits() {
    let mut d = desk();
    assert_eq!(d.create(1, 0, 5), Err(E_INVAL));
    assert_eq!(d.create(1, 5, MAX_SIDE + 1), Err(E_INVAL));
    assert_eq!(d.create(1, usize::MAX, 1), Err(E_INVAL));
    for _ in 0..PER_OWNER {
        d.create(1, 10, 10).unwrap();
    }
    assert_eq!(d.create(1, 10, 10), Err(E_LIMIT));
    for o in 2..5 {
        for _ in 0..PER_OWNER {
            d.create(o, 1, 1).unwrap();
        }
    }
    assert_eq!(d.create(9, 1, 1), Err(E_LIMIT)); // 16 windows
    let mut d = desk();
    d.create(1, MAX_SIDE, MAX_SIDE).unwrap(); // the whole pixel budget
    assert_eq!(d.create(2, 1, 1), Err(E_LIMIT));
    d.close(0);
    assert_eq!(d.create(2, 1, 1), Ok(0));
}

#[test]
fn malformed_draws_change_nothing() {
    let mut d = desk();
    let s = d.create(1, 4, 3).unwrap();
    let all = vec![0x11; 12];
    d.draw(s, (0, 0, 4, 3), &all).unwrap();
    for (rect, n) in [
        ((1, 0, 4, 3), 12),             // past the right edge
        ((0, 3, 1, 1), 1),              // below the content
        ((0, 0, 2, 2), 3),              // a length that is not w * h
        ((usize::MAX, 0, 2, 1), 2),     // overflow
        ((0, 0, usize::MAX, 2), 2),     // overflow of w * h
        ((0, usize::MAX - 1, 1, 3), 3), // overflow of y + h
    ] {
        assert_eq!(d.draw(s, rect, &vec![0x22; n]), Err(E_INVAL), "{rect:?}");
    }
    assert_eq!(d.draw(5, (0, 0, 1, 1), &[0]), Err(E_INVAL)); // an empty slot
    assert_eq!(d.draw(99, (0, 0, 1, 1), &[0]), Err(E_INVAL));
    assert!(d.window(s).unwrap().px.iter().all(|&p| p == 0x11));
    d.draw(s, (1, 1, 2, 2), &[1, 2, 3, 4]).unwrap();
    d.draw(s, (3, 2, 0, 0), &[]).unwrap();
    let px = &d.window(s).unwrap().px;
    assert_eq!(&px[4..8], &[0x11, 1, 2, 0x11]);
    assert_eq!(&px[8..12], &[0x11, 3, 4, 0x11]);
}

#[test]
fn keyboard_focus_and_navigation() {
    let mut d = desk();
    let a = d.create(1, 100, 50).unwrap();
    let b = d.create(2, 100, 50).unwrap();
    assert_eq!(d.focus(), Some(b));
    assert_eq!(events(&mut d, a), [Event::Focus(true), Event::Focus(false)]);
    assert_eq!(events(&mut d, b), [Event::Focus(true)]);
    d.key(u32::from(b'x'), 0);
    assert_eq!(events(&mut d, b), [Event::Key { code: 120, mods: 0 }]);
    // Alt+Tab returns to the previously focused window.
    switch(&mut d, ALT);
    assert_eq!(d.focus(), Some(a));
    assert_eq!(d.stack().map(|w| w.0).collect::<Vec<_>>(), [b, a]);
    assert_eq!(events(&mut d, a), [Event::Focus(true)]);
    assert_eq!(events(&mut d, b), [Event::Focus(false)]);
    switch(&mut d, ALT);
    assert_eq!(d.focus(), Some(b));
    // Alt+arrows move the focused window, Alt+Shift+arrows resize it.
    let (x, y) = (d.window(b).unwrap().x, d.window(b).unwrap().y);
    d.key(K_RIGHT, ALT);
    d.key(K_DOWN, ALT);
    assert_eq!(
        (d.window(b).unwrap().x, d.window(b).unwrap().y),
        (x + 8, y + 8)
    );
    d.draw(b, (0, 0, 1, 1), &[7]).unwrap();
    events(&mut d, b);
    d.key(K_RIGHT, ALT | SHIFT);
    d.key(K_UP, ALT | SHIFT);
    let w = d.window(b).unwrap();
    assert_eq!((w.w, w.h, w.px[0]), (108, 42, 7));
    // Two resizes before a read arrive as the last one.
    assert_eq!(events(&mut d, b), [Event::Resize { w: 108, h: 42 }]);
    // The size stops at the minimum, the position at the screen.
    for _ in 0..100 {
        d.key(K_LEFT, ALT | SHIFT);
        d.key(K_UP, ALT);
    }
    let w = d.window(b).unwrap();
    assert_eq!((w.w, w.y), (MIN_W, 0));
    // Other keys with Alt go to the window.
    d.key(u32::from(b'q'), ALT);
    assert_eq!(
        events(&mut d, b).last(),
        Some(&Event::Key {
            code: 113,
            mods: ALT
        })
    );
}

/// The characters typed with `bytes`, and every press's modifiers.
fn typed(k: &mut Keys, bytes: &[u8]) -> (Vec<u8>, Vec<u32>) {
    bytes
        .iter()
        .flat_map(|&b| k.scan(b))
        .map(|(c, m)| (c as u8, m))
        .unzip()
}

#[test]
fn gui37_layouts_and_dead_keys() {
    use crate::kbd::Layout;
    let mut de = Keys::new(Layout::De);
    // y and z swap; Shift+2 is a quote; AltGr+Q is @ without Alt; AltGr+A stays Alt+a.
    let (text, mods) = typed(&mut de, &[0x15, 0x2C, 0x2A, 0x03, 0xAA]);
    assert_eq!((&text[..], &mods[..]), (&b"zy\""[..], &[0, 0, SHIFT][..]));
    let (text, mods) = typed(&mut de, &[0xE0, 0x38, 0x10, 0x1E, 0xE0, 0xB8]);
    assert_eq!((&text[..], &mods[..]), (&b"@a"[..], &[0, ALT][..]));
    // Left Alt is never AltGr.
    assert_eq!(
        typed(&mut de, &[0x38, 0x10, 0xB8]),
        (b"q".to_vec(), vec![ALT])
    );
    // Dead ^: Space gives it alone, a letter follows it, Escape drops it, a second dead
    // key gives both, and a key without an ASCII character keeps it waiting.
    assert_eq!(typed(&mut de, &[0x29, 0xA9, 0x39]).0, b"^");
    assert_eq!(typed(&mut de, &[0x29, 0x1E]).0, b"^a");
    assert_eq!(typed(&mut de, &[0x29, 0x01]).0, b"\x1b");
    assert_eq!(
        typed(&mut de, &[0x29, 0x1D, 0x2A, 0x01, 0x81, 0xAA, 0x9D, 0x1E]),
        (b"\x1ba".to_vec(), vec![CTRL | SHIFT, 0])
    );
    assert_eq!(typed(&mut de, &[0x29, 0x2A, 0x0D, 0xAA]).0, b"^`");
    assert_eq!(
        typed(&mut de, &[0x29, 0x28, 0xE0, 0x48, 0x12]).0[1..],
        *b"^e"
    );
    // With Ctrl the dead key is its accent at once, for shortcuts.
    assert_eq!(
        typed(&mut de, &[0x1D, 0x29, 0x9D]),
        (b"^".to_vec(), vec![CTRL])
    );
    // A waiting accent survives modifiers and an overrun keeps the layout.
    assert_eq!(typed(&mut de, &[0x29, 0x2A, 0x12, 0xAA]).0, b"^E");
    assert_eq!(typed(&mut de, &[0xFF, 0x15]).0, b"z");
    let mut intl = Keys::new(Layout::UsIntl);
    assert_eq!(
        typed(&mut intl, &[0x28, 0x39, 0x2A, 0x28, 0xAA, 0x1E]).0,
        b"'\"a"
    );
    assert_eq!(
        typed(&mut intl, &[0x29, 0x29, 0x2A, 0x07, 0xAA, 0x39]).0,
        b"``^"
    );
    // US-International has no AltGr: right Alt stays Alt.
    assert_eq!(
        typed(&mut intl, &[0xE0, 0x38, 0x10, 0xE0, 0xB8]),
        (b"q".to_vec(), vec![ALT])
    );
    // A desk's layout reaches both decoders and drops a waiting accent.
    let mut d = desk();
    let a = d.create(1, 10, 10).unwrap();
    events(&mut d, a);
    d.set_input(Layout::De, 100);
    for b in [0x15, 0x95, 0x29, 0xA9] {
        d.scan(b);
    }
    d.set_input(Layout::Us, 100);
    d.usb_scan(0x15);
    d.scan(0x29);
    let keys: Vec<_> = events(&mut d, a)
        .into_iter()
        .filter_map(|e| match e {
            Event::Key { code, .. } => Some(code as u8),
            _ => None,
        })
        .collect();
    assert_eq!(keys, b"zy`");
}

#[test]
fn gui37_usb_accent_detach_and_altgr() {
    let mut d = desk();
    let a = d.create(1, 10, 10).unwrap();
    events(&mut d, a);
    d.set_input(Layout::De, 100);
    let mut keyboard = crate::hid::Typist::new(0x2b);
    for departing in [2, 1] {
        d.usb_scan_from(1, 0x29);
        d.usb_scan_from(1, 0xa9);
        d.usb_detach(departing, &breaks(&mut keyboard));
        d.usb_scan_from(1, 0x1e);
        d.usb_scan_from(1, 0x9e);
    }
    for (modifier, letter) in SOURCES {
        for right in [true, false] {
            if right {
                modifier(&mut d, 0xe0);
            }
            modifier(&mut d, 0x38);
            letter(&mut d, 0x10);
            letter(&mut d, 0x90);
            if right {
                modifier(&mut d, 0xe0);
            }
            modifier(&mut d, 0xb8);
        }
    }
    let keys: Vec<_> = events(&mut d, a)
        .into_iter()
        .filter_map(|e| match e {
            Event::Key { code, mods } => Some((code as u8, mods)),
            _ => None,
        })
        .collect();
    assert_eq!(
        keys,
        [
            (b'^', 0),
            (b'a', 0),
            (b'a', 0),
            (b'@', 0),
            (b'q', ALT),
            (b'@', 0),
            (b'q', ALT)
        ]
    );
}

#[test]
fn gui37_pointer_speed() {
    let mut s = Speed::new(50);
    // Odd steps carry their half; a move and its reverse come home.
    let steps: Vec<_> = [1, 1, 1, -3, 127]
        .iter()
        .map(|&d| s.scale(d, -d).0)
        .collect();
    assert_eq!(steps, [0, 1, 0, -1, 63]);
    assert_eq!(s.scale(1, 0).0, 1);
    let mut fast = Speed::new(400);
    assert_eq!(fast.scale(-127, 3), (-508, 12));
    let mut s = Speed::new(25);
    assert_eq!((0..8).map(|_| s.scale(1, 1).1).sum::<i64>(), 2);
    assert_eq!(Speed::new(400).scale(i64::MAX, i64::MIN).0, i64::MAX / 100);
    let mut d = desk();
    d.mouse_report(-10_000, -10_000, 0, 0);
    d.set_input(crate::kbd::Layout::Us, 200);
    d.mouse_report(10, 7, 0, 0);
    assert_eq!(d.ptr, (20, 14));
    d.set_input(crate::kbd::Layout::Us, 50);
    d.mouse_report(5, 5, 0, 0);
    d.mouse_report(5, 5, 0, 0);
    assert_eq!(d.ptr, (25, 19));
}

#[test]
fn scan_codes() {
    let mut k = Keys::default();
    let mut keys = |bytes: &[u8]| bytes.iter().flat_map(|&b| k.scan(b)).collect::<Vec<_>>();
    assert_eq!(keys(&[0x1E, 0x9E]), [(u32::from(b'a'), 0)]);
    assert_eq!(
        keys(&[0x2A, 0x1E, 0x9E, 0xAA, 0x1E]),
        [(65, SHIFT), (97, 0)]
    );
    assert_eq!(keys(&[0x38, 0x0F, 0x8F, 0xB8]), [(9, ALT)]);
    // An extended arrow with the fake shifts some keyboards send around it.
    assert_eq!(
        keys(&[0xE0, 0x2A, 0xE0, 0x4D, 0xE0, 0xCD, 0xE0, 0xAA]),
        [(K_RIGHT, 0)]
    );
    assert_eq!(keys(&[0x1D, 0x2E, 0x9D]), [(u32::from(b'c'), CTRL)]);
    // GUI27: Esc stays Esc under Shift and Ctrl, unlike the original's Shift table.
    assert_eq!(
        keys(&[0x1D, 0x2A, 0x01, 0x81, 0xAA, 0x9D]),
        [(0x1B, CTRL | SHIFT)]
    );
    assert_eq!(keys(&[0x3B, 0xE0, 0x5B]), []); // F1 has no code; a Windows key is a modifier
    assert_eq!(keys(&[0x39, 0xE0, 0xDB, 0x39]), [(0x20, SUPER), (0x20, 0)]);
    // The right Windows key, with Shift; a bare 0x5B is no Windows key.
    assert_eq!(
        keys(&[0xE0, 0x5C, 0x2A, 0x1E, 0xAA, 0xE0, 0xDC, 0x5B, 0x1E]),
        [(65, SUPER | SHIFT), (97, 0)]
    );
    // Releasing one of a pair keeps the other's bit; Ctrl and Alt have pairs too.
    assert_eq!(
        keys(&[0xE0, 0x5B, 0xE0, 0x5C, 0xE0, 0xDB, 0x39, 0xE0, 0xDC, 0x39]),
        [(0x20, SUPER), (0x20, 0)]
    );
    assert_eq!(
        keys(&[
            0x2A, 0x36, 0xAA, 0x1E, 0x1D, 0xE0, 0x1D, 0x9D, 0x1E, 0xB6, 0xE0, 0x9D
        ]),
        [(65, SHIFT), (65, SHIFT | CTRL)]
    );
    // An overrun releases every modifier.
    assert_eq!(keys(&[0x38, 0x2A, 0xFF, 0x1E]), [(97, 0)]);
}

#[test]
fn credential_capture_lifetime() {
    for mods in [0, ALT] {
        let mut d = desk();
        let mut px = vec![0; 640 * 480];
        let mut s = Surface::new(640, 480, 640, true, &mut px).unwrap();
        let parent = d.create(7, 240, 128).unwrap();
        let rect = [8, 8, 96, 48];
        d.key(K_PRINT, mods);
        assert!(d.capture.is_some());
        assert_eq!(d.credential_modal(8, parent, rect), Err(E_INVAL));
        assert!(d.capture.is_some());
        let child = d.credential_modal(7, parent, rect).unwrap();
        assert!(d.capture.is_none());
        d.draw(child, (0, 0, 96, 48), &[0x17cf59; 96 * 48]).unwrap();
        d.compose(&mut s);
        d.key(K_PRINT, mods);
        assert!(d.capture.is_none());
        assert!(d.resize(child, 112, 64));
        let other = d.create(8, 144, 64).unwrap();
        d.key(K_PRINT, mods);
        assert!(d.capture.is_none());
        d.capture = Some(Capture::Screen);
        d.capture(&s, |_| panic!("capture during protection"));
        d.close(other);
        d.close(child);
        let reused = d.create_child(7, parent, WS_MODAL, rect).unwrap();
        assert_eq!(child, reused);
        d.compose(&mut s);
        d.key(K_PRINT, mods);
        let mut saved = false;
        d.capture(&s, |image| {
            let sentinel = [0x17, 0xcf, 0x59].repeat(4);
            assert!(!image.windows(12).any(|p| p == sentinel));
            saved = true;
            None
        });
        assert!(saved);
        d.close(reused);
        d.credential_modal(7, parent, rect).unwrap();
        d.key(K_PRINT, mods);
        d.close(parent);
        assert!(!d.capture_blocked());
        assert!(d.capture.is_none());
    }
}

#[test]
fn screenshot_edges() {
    let mut d = desk();
    let mut px = vec![0; 640 * 480];
    let s = Surface::new(640, 480, 640, true, &mut px).unwrap();
    d.key(K_PRINT, ALT);
    let a = d.create(1, 80, 40).unwrap();
    d.capture(&s, |_| panic!("no focus at request"));
    d.key(K_PRINT, ALT);
    d.close(a);
    assert_eq!(d.create(1, 80, 40).unwrap(), a);
    d.capture(&s, |_| panic!("reused slot"));
    d.key(K_PRINT, ALT);
    d.key(0x6b, SUPER);
    d.key(0x1b, 0);
    d.capture(&s, |_| panic!("interrupted focus"));
    d.set_live_session(true);
    d.key(K_PRINT, 0);
    d.capture(&s, |_| panic!("no installed drive"));
    d.set_live_session(false);
    for b in [0xe0, 0x2a, 0xe0, 0x37] {
        d.scan(b);
    }
    d.key(K_PRINT, ALT); // cannot replace a pending screen
    let mut calls = 0;
    d.capture(&s, |p| {
        assert!(p.starts_with(b"P6\n640 480\n255\n"));
        calls += 1;
        None // failed commit
    });
    assert_eq!(calls, 1);
    assert!(d.history.is_empty());
    for b in [0xe0, 0x37, 0xe0, 0xb7, 0xe0, 0xaa] {
        d.scan(b);
    }
    d.capture(&s, |_| panic!("repeat or release"));
    for b in [0x38, 0x54, 0xd4, 0xb8] {
        d.scan(b);
    }
    assert_eq!(d.ps2.mods(), 0);
    d.capture(&s, |p| {
        assert!(p.starts_with(b"P6\n86 67\n255\n"));
        Some("Shot0001.PPM".into())
    });
    assert_eq!(d.notice(), b"Shot0001.PPM");
    assert_eq!(d.history.len(), 1);
    assert_eq!(d.history[0].title, b"Screenshot saved");
    d.capture(&s, |_| panic!("already consumed"));

    // Alt from PS/2 and Print Screen from USB share modifiers. Typematic
    // makes and the synthetic release on detach must not take another shot.
    let mut usb = crate::hid::Typist::new(0);
    d.scan(0x38);
    usb.report(&[0, 0, 0x46, 0, 0, 0, 0, 0], 0, &mut |b| d.usb_scan(b))
        .unwrap();
    assert!(matches!(d.capture.take(), Some(Capture::Window(_))));
    usb.poll(1000, &mut |b| d.usb_scan(b));
    d.usb_detach(0, &breaks(&mut usb));
    d.scan(0xb8);
    assert!(d.capture.is_none());
    assert_eq!(d.usb.mods() | d.ps2.mods(), 0);
    for b in [0x1d, 0xe0, 0x37, 0xe0, 0xb7, 0x9d] {
        d.scan(b);
    }
    assert!(d.capture.is_none());
}

#[test]
fn screenshot_names() {
    let mut entries = [
        vec![b"Shot0001.PPM".to_vec()],
        vec![
            b"Shot0003.PPM".to_vec(),
            b"Shot0002.PPM.tmp".to_vec(),
            b"Shot0002x.PPM".to_vec(),
            b"Shot0000.PPM".to_vec(),
            b"Shot-002.PPM".to_vec(),
        ],
    ];
    assert_eq!(screenshot_name(&entries).as_deref(), Some("Shot0002.PPM"));
    entries[1] = (2..=SHOT_LIMIT)
        .rev()
        .map(|n| alloc::format!("Shot{n:04}.PPM").into_bytes())
        .collect();
    assert_eq!(screenshot_name(&entries), None);
    entries[1].remove(0);
    assert_eq!(screenshot_name(&entries).as_deref(), Some("Shot9999.PPM"));
}

#[test]
fn screenshot_two_keyboards() {
    let mut d = desk();
    let mut a = crate::hid::Typist::new(0);
    let mut b = crate::hid::Typist::new(0);
    let down = [0, 0, 0x46, 0, 0, 0, 0, 0];
    for keyboard in [&mut a, &mut b] {
        keyboard
            .report(&down, 0, &mut |byte| d.usb_scan(byte))
            .unwrap();
        assert!(matches!(d.capture.take(), Some(Capture::Screen)));
    }
    b.report(&[0; 8], 1, &mut |byte| d.usb_scan(byte)).unwrap();
    a.poll(1000, &mut |byte| d.usb_scan(byte));
    a.report(&down, 1001, &mut |byte| d.usb_scan(byte)).unwrap();
    d.usb_detach(0, &breaks(&mut a));
    assert!(d.capture.is_none());
    a.report(&down, 1002, &mut |byte| d.usb_scan(byte)).unwrap();
    assert!(matches!(d.capture, Some(Capture::Screen)));
}

#[test]
fn screenshot_pixels() {
    for scale in [1, 2] {
        let (w, h) = (320 * scale + 1, 240 * scale + 1);
        for bgr in [false, true] {
            let mut px = vec![0xDEADBEEF; (w + 7) * h];
            let mut s = Surface::new(w, h, w + 7, bgr, &mut px).unwrap();
            let mut d = Desk::new(w, h, scale);
            let a = d.create(1, 80, 40).unwrap();
            put(&mut d, a, -3, 19);
            d.compose(&mut s);
            for (mods, x1, y0, y1) in [(0, w, 0, h), (ALT, 83 * scale, 19 * scale, 86 * scale)] {
                let mut want = alloc::format!("P6\n{x1} {}\n255\n", y1 - y0).into_bytes();
                for y in y0..y1 {
                    for x in 0..x1 {
                        let rgb = s.get(x, y);
                        want.extend([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
                    }
                }
                d.key(K_PRINT, mods);
                let mut saved = false;
                d.capture(&s, |p| {
                    assert!(p == want);
                    saved = true;
                    Some("test.PPM".into())
                });
                assert!(saved);
            }
        }
    }
}

#[test]
fn global_keys() {
    // One action per key, and only exact modifiers act.
    for (i, g) in GLOBAL_KEYS.iter().enumerate() {
        assert!(GLOBAL_KEYS[..i].iter().all(|h| (h.0, h.1) != (g.0, g.1)));
    }
    let (mut d, _a, b) = shell_desk();
    d.key(u32::from(b' '), SUPER);
    assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Launcher), None));
    d.key(u32::from(b' '), SUPER);
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    d.key(u32::from(b' '), ALT);
    d.key(u32::from(b' '), SUPER); // either binding closes what the other opened
    assert_eq!(d.chrome(), None);
    events(&mut d, b);
    for mods in [SUPER | SHIFT, ALT | CTRL, CTRL] {
        d.key(u32::from(b' '), mods);
    }
    d.key(9, ALT | CTRL);
    d.key(u32::from(b'x'), SUPER);
    assert_eq!(d.chrome(), None);
    assert_eq!(
        events(&mut d, b),
        [
            Event::Key {
                code: 0x20,
                mods: SUPER | SHIFT
            },
            Event::Key {
                code: 0x20,
                mods: ALT | CTRL
            },
            Event::Key {
                code: 0x20,
                mods: CTRL
            },
            Event::Key {
                code: 9,
                mods: ALT | CTRL
            },
            Event::Key {
                code: u32::from(b'x'),
                mods: SUPER
            },
        ]
    );
}

#[test]
fn pointer_focus_move_resize_and_content() {
    let mut d = desk();
    let a = d.create(1, 100, 50).unwrap(); // frame at 16,16
    let b = d.create(2, 100, 50).unwrap(); // frame at 40,40, on top
    put(&mut d, a, 16, 16);
    put(&mut d, b, 40, 40);
    events(&mut d, a);
    events(&mut d, b);
    d.pointer(-1000, -1000, 0);
    assert_eq!(d.ptr, (0, 0));
    // Press on a's title bar where b does not cover it: a comes on top with the focus.
    d.pointer(20, 20, 1);
    assert_eq!(d.focus(), Some(a));
    assert_eq!(d.stack().last().map(|w| w.0), Some(a));
    // Dragging moves it; releasing ends the move.
    d.pointer(30, 5, 1);
    d.pointer(0, 0, 0);
    assert_eq!((d.window(a).unwrap().x, d.window(a).unwrap().y), (46, 21));
    d.pointer(10, 10, 0);
    assert_eq!(d.window(a).unwrap().x, 46);
    // The bottom right corner of a's frame: 46 + 106 - 1, 21 + 65 - 1.
    let at = d.ptr;
    d.pointer(151 - at.0, 85 - at.1, 1);
    d.pointer(20, 10, 1);
    d.pointer(0, 0, 0);
    let w = d.window(a).unwrap();
    assert_eq!((w.w, w.h), (120, 60));
    // A press in a's content: pointer events in content coordinates, also past the edge
    // while held, then the release.
    events(&mut d, a);
    let at = d.ptr;
    let (cx, cy) = (46 + BORDER, 21 + TITLE);
    d.pointer(cx + 5 - at.0, cy + 7 - at.1, 1);
    d.pointer(-10, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(
        events(&mut d, a),
        [
            Event::Pointer {
                x: 5,
                y: 7,
                buttons: 1
            },
            Event::Pointer {
                x: -5,
                y: 7,
                buttons: 1
            },
            Event::Pointer {
                x: -5,
                y: 7,
                buttons: 0
            },
        ]
    );
    assert_eq!(events(&mut d, b), [Event::Focus(false)]);
    // Hovering over b's content goes to b without focusing it; motion is coalesced.
    let bw = d.window(b).unwrap();
    let (bx, by) = (
        bw.x + BORDER + bw.w as i64 - 2,
        bw.y + TITLE + bw.h as i64 - 2,
    );
    let at = d.ptr;
    d.pointer(bx - at.0, by - at.1, 0);
    d.pointer(-1, 0, 0);
    assert_eq!(
        events(&mut d, b),
        [Event::Pointer {
            x: 97,
            y: 48,
            buttons: 0
        }]
    );
    assert_eq!(d.focus(), Some(a));
}

#[test]
fn queued_slider_drags_keep_the_press_and_last_motion() {
    let mut d = desk();
    let w = d.create(1, 416, 284).unwrap();
    let (x, y, _, _) = geometry(&d, w);
    to_at(&mut d, (x + BORDER + 24, y + TITLE + 161));
    events(&mut d, w);
    // Neither drag is polled until after both releases. Only the first
    // starts inside the slider (16..400).
    for dx in [193, -193] {
        d.pointer(0, 0, 1);
        d.pointer(dx, 0, 1);
        d.pointer(dx, 0, 1);
        d.pointer(0, 0, 0);
    }
    let pointer = |x, buttons| Event::Pointer { x, y: 161, buttons };
    assert_eq!(
        events(&mut d, w),
        [
            pointer(24, 1),
            pointer(410, 1),
            pointer(410, 0),
            pointer(410, 1),
            pointer(24, 1),
            pointer(24, 0),
        ]
    );
    assert!(d.grab.is_none());
}

#[test]
fn slider_release_displaces_motion_at_capacity() {
    for keys in [QUEUE - 3, QUEUE - 2] {
        let mut d = desk();
        let w = d.create(1, 416, 284).unwrap();
        put(&mut d, w, 16, 16);
        to_at(&mut d, (19 + 24, 40 + 161));
        events(&mut d, w);
        for _ in 0..keys {
            d.key(u32::from(b'k'), 0);
        }
        d.pointer(0, 0, 1);
        d.pointer(90, 0, 1);
        d.pointer(90, 0, 1);
        d.pointer(1, 0, 0);
        let got = events(&mut d, w);
        let pointer = |x, buttons| Event::Pointer { x, y: 161, buttons };
        assert_eq!(got.len(), QUEUE);
        assert!(got[..keys].iter().all(|e| matches!(e, Event::Key { .. })));
        assert_eq!(got[keys], pointer(24, 1));
        if keys == QUEUE - 3 {
            assert_eq!(got[keys + 1], pointer(204, 1));
        }
        assert_eq!(got[QUEUE - 1], pointer(205, 0));
        assert_eq!(d.window(w).unwrap().dropped, u32::from(keys == QUEUE - 2));
    }
}

#[test]
fn wallpaper_hold_over_slider_is_hover_until_a_content_press() {
    let mut d = desk();
    let w = d.create(1, 416, 284).unwrap();
    put(&mut d, w, 16, 16);
    events(&mut d, w);
    let pointer = |x, buttons| Event::Pointer { x, y: 161, buttons };
    d.pointer(-1000, -1000, 1);
    d.pointer(19 + 24, 40 + 161, 1);
    assert_eq!(events(&mut d, w), [pointer(24, 0)]);
    assert_eq!(d.focus(), Some(w));
    let other = d.create(2, 40, 40).unwrap();
    d.pointer(10, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(events(&mut d, w), [Event::Focus(false), pointer(34, 0)]);
    assert_eq!(d.focus(), Some(other));
    d.pointer(0, 0, 1);
    d.pointer(410, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(
        events(&mut d, w),
        [
            Event::Focus(true),
            pointer(34, 1),
            pointer(444, 1),
            pointer(444, 0)
        ]
    );
    assert!(d.grab.is_none());
}

fn pointer_at_row_six(x: i32, buttons: u32) -> Event {
    Event::Pointer { x, y: 6, buttons }
}

#[test]
fn pointer_boundary_release_after_press_and_keys() {
    let (mut d, w) = one_window();
    d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
    for _ in 0..QUEUE - 1 {
        d.key(u32::from(b'k'), 0);
    }
    d.pointer(20, 0, 0);
    let got = events(&mut d, w);
    assert_eq!(got.len(), QUEUE);
    assert_eq!(got[0], pointer_at_row_six(7, 1));
    assert_eq!(got[QUEUE - 1], pointer_at_row_six(27, 0));
    assert_eq!(d.window(w).unwrap().dropped, 1);
}

#[test]
fn pointer_boundary_mixed_release_takes_motion_slot() {
    let (mut d, w) = one_window();
    for _ in 0..QUEUE - 2 {
        d.key(u32::from(b'k'), 0);
    }
    d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
    d.pointer(10, 0, 1);
    d.pointer(10, 0, 2);
    let got = events(&mut d, w);
    assert_eq!(got.len(), QUEUE);
    assert_eq!(got[QUEUE - 2], pointer_at_row_six(7, 1));
    assert_eq!(got[QUEUE - 1], pointer_at_row_six(27, 2));
    d.pointer(1, 0, 0);
    assert_eq!(events(&mut d, w), [pointer_at_row_six(28, 0)]);
}

#[test]
fn saturated_swaps_keep_first_release_and_decline_new_presses() {
    let (mut d, w) = one_window();
    let p = pointer_at_row_six;
    d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
    assert_eq!(events(&mut d, w), [p(7, 1)]);
    // The reader stops after primary down. Each swap may need a release
    // and a new press at the same position.
    for i in 0..=QUEUE {
        d.pointer(1, 0, if i % 2 == 0 { 2 } else { 4 });
    }
    let got = events(&mut d, w);
    // Sixty mixed transitions leave room for the last owed release
    // and three window state events. Further presses are declined.
    assert_eq!(got.len(), 61);
    for (i, event) in got[..60].iter().enumerate() {
        assert_eq!(*event, p(8 + i as i32, if i % 2 == 0 { 2 } else { 4 }));
    }
    assert_eq!(got[60], p(68, 0));
    // Draining the queue cannot revive the last rejected press.
    d.pointer(1, 0, 2);
    d.pointer(1, 0, 0);
    d.pointer(1, 0, 2);
    d.pointer(1, 0, 0);
    assert_eq!(events(&mut d, w), [p(74, 0), p(75, 2), p(76, 0)]);
}

#[test]
fn saturated_swaps_keep_unread_press_and_remaining_release() {
    let (mut d, w) = one_window();
    let p = pointer_at_row_six;
    d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
    d.pointer(20, 0, 3);
    for i in 0..QUEUE - 1 {
        d.pointer(0, 0, if i % 2 == 0 { 5 } else { 3 });
    }
    // The original primary stays held across all swaps. Its release
    // must still fit, even with competing state events and no polling.
    d.request_close(w);
    d.send(w, Event::Resize { w: 100, h: 50 });
    d.create(2, 40, 40).unwrap();
    d.pointer(1, 0, 0);
    let got = events(&mut d, w);
    assert_eq!(&got[..2], &[p(7, 1), p(27, 3)]);
    assert_eq!(got.len(), QUEUE);
    assert_eq!(got[59], p(27, 1));
    assert!(got.ends_with(&[
        Event::Close,
        Event::Resize { w: 100, h: 50 },
        Event::Focus(false),
        p(28, 0)
    ]));
    assert!(d.grab.is_none());
}

#[test]
fn pointer_boundary_grab_only_owns_content_presses() {
    for (outside, inside) in [(1, 2), (2, 1)] {
        let (mut d, w) = one_window();
        d.pointer(-1000, -1000, outside);
        d.pointer(130, 130, outside | inside);
        d.pointer(1, 0, outside | inside);
        d.pointer(1, 0, outside);
        let p = pointer_at_row_six;
        assert_eq!(events(&mut d, w), [p(27, inside), p(28, inside), p(29, 0)]);
        assert!(d.grab.is_none());
        d.pointer(1, 0, 0);
        d.pointer(1, 0, outside);
        d.pointer(1, 0, 0);
        assert_eq!(events(&mut d, w), [p(30, 0), p(31, outside), p(32, 0)]);
    }
}

#[test]
fn pointer_boundary_rejected_press_stays_rejected_until_release() {
    let (mut d, w) = one_window();
    for _ in 0..QUEUE {
        d.key(u32::from(b'k'), 0);
    }
    d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
    assert_eq!(events(&mut d, w).len(), QUEUE);
    d.pointer(20, 0, 1);
    d.pointer(1, 0, 3);
    d.pointer(1, 0, 0);
    let p = pointer_at_row_six;
    assert_eq!(events(&mut d, w), [p(27, 0), p(28, 2), p(29, 0)]);
    d.pointer(1, 0, 1);
    d.pointer(1, 0, 0);
    assert_eq!(events(&mut d, w), [p(30, 1), p(31, 0)]);
}

#[test]
fn pointer_boundary_hover_cannot_move_release() {
    let (mut d, w) = one_window();
    d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
    d.pointer(10, 0, 0);
    d.pointer(10, 0, 0);
    d.pointer(10, 0, 0);
    let p = pointer_at_row_six;
    assert_eq!(events(&mut d, w), [p(7, 1), p(17, 0), p(37, 0)]);
}

#[test]
fn queue_bound_and_close() {
    let mut d = desk();
    let a = d.create(1, 10, 10).unwrap();
    let b = d.create(2, 10, 10).unwrap();
    events(&mut d, b);
    for _ in 0..QUEUE + 6 {
        d.key(u32::from(b'k'), 0);
    }
    assert_eq!(d.window(b).unwrap().dropped, 6);
    assert_eq!(events(&mut d, b).len(), QUEUE);
    events(&mut d, a);
    // The focus passes to the window left.
    d.close(b);
    assert_eq!(d.focus(), Some(a));
    assert_eq!(events(&mut d, a), [Event::Focus(true)]);
    d.close(b);
    assert_eq!(d.event(b), None);
    assert_eq!(d.create(2, MAX_SIDE, MAX_SIDE - 1), Ok(b));
}

#[test]
fn settings_wakes_every_window_even_with_full_input() {
    let (mut d, a) = one_window();
    let b = d.create(2, 20, 20).unwrap();
    events(&mut d, a);
    events(&mut d, b);
    for _ in 0..QUEUE {
        d.key(b'x' as u32, 0);
    }
    d.send(b, Event::Close);
    for _ in 0..QUEUE {
        d.settings_changed();
    }
    assert!(d.pending(a));
    assert_eq!(events(&mut d, a), [Event::Settings]);
    assert!(!d.pending(a));
    assert_eq!(d.event(b), Some(Event::Settings));
    let input = events(&mut d, b);
    assert_eq!(input.len(), QUEUE);
    assert_eq!(input.last(), Some(&Event::Close));
    assert!(!input.contains(&Event::Settings));
    assert_eq!(Event::Settings.record(), 7u128.to_le_bytes());
}

/// A theme change repaints the whole desk in the new palette at either scale (GUI33).
#[test]
fn theme_change_repaints_desk() {
    for k in [1, 2] {
        let (w, h) = (640 * k, 480 * k);
        let mut d = Desk::new(w, h, k);
        let a = d.create(1, 200, 100).unwrap();
        put(&mut d, a, 40, 40);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        d.compose(&mut s).unwrap();
        assert_eq!(d.compose(&mut s), None);
        events(&mut d, a);
        let p = ui::palette(ui::Theme::Light, ui::Accent::Purple);
        ui::set_theme(ui::Theme::Light, ui::Accent::Purple);
        d.settings_changed();
        let area = d.compose(&mut s).unwrap();
        ui::set_theme(ui::Theme::Dark, ui::Accent::Blue);
        assert_eq!((area.x0, area.y0, area.x1, area.y1), (0, 0, w, h));
        assert_eq!(s.get(w - 1, 0), p.desk_top);
        assert_eq!(s.get(w - 1, h - 1), p.panel_bg);
        let bar = ((40 + 4) * k, (40 + TITLE as usize - 4) * k);
        assert_eq!(s.get(bar.0, bar.1), p.bar_on);
        let line = (40 + TITLE as usize - 1) * k;
        assert_eq!(s.get(bar.0, line), p.focus);
        assert_eq!(events(&mut d, a), [Event::Settings]);
        // Back in dark, a full repaint matches the palette from before themes.
        d.settings_changed();
        d.compose(&mut s).unwrap();
        assert_eq!(s.get(w - 1, h - 1), PANEL_BG);
        assert_eq!(s.get(bar.0, bar.1), BAR_ON);
    }
}

/// A full queue keeps the last size and every focus change; old input makes room.
#[test]
fn state_events_kept() {
    let mut d = desk();
    let a = d.create(1, 20, 20).unwrap();
    events(&mut d, a);
    for _ in 0..70 {
        d.key(K_RIGHT, ALT | SHIFT);
    }
    assert_eq!(events(&mut d, a), [Event::Resize { w: 580, h: 20 }]);
    for _ in 0..70 {
        d.key(u32::from(b'k'), 0);
    }
    d.create(2, 10, 10).unwrap(); // a loses the focus with a full queue
    assert_eq!(d.window(a).unwrap().dropped, 7); // six keys, then one for the focus
    let got = events(&mut d, a);
    assert_eq!((got.len(), got.last()), (QUEUE, Some(&Event::Focus(false))));
}

/// A move or resize grab ends with its window: later motion changes no other window.
#[test]
fn grabs_end_on_close() {
    for at in [(20, 20), (30, 80)] {
        // a's title bar, then a's bottom border left of b
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap();
        let b = d.create(2, 100, 50).unwrap();
        put(&mut d, a, 16, 16);
        put(&mut d, b, 40, 40);
        d.pointer(-1000, -1000, 0);
        d.pointer(at.0, at.1, 1);
        assert_eq!(d.focus(), Some(a));
        d.close(a);
        events(&mut d, b);
        d.pointer(30, 30, 1);
        d.pointer(0, 0, 0);
        let w = d.window(b).unwrap();
        assert_eq!((w.x, w.y, w.w, w.h), (40, 40, 100, 50));
    }
}

#[test]
fn resize_bounds() {
    let mut d = desk();
    let a = d.create(1, MAX_SIDE, MAX_SIDE - 8).unwrap();
    let b = d.create(2, 128, 128).unwrap(); // the pixel budget is now full
    switch(&mut d, ALT);
    events(&mut d, a);
    d.key(K_DOWN, ALT | SHIFT); // 16,384 more: refused
    assert_eq!((d.window(a).unwrap().h, d.event(a)), (MAX_SIDE - 8, None));
    d.close(a);
    d.close(b);
    let a = d.create(1, MAX_SIDE - 6, 10).unwrap();
    d.key(K_RIGHT, ALT | SHIFT);
    assert_eq!(d.window(a).unwrap().w, MAX_SIDE); // clamped
    d.close(a);
    // A window below the minimum never grows on a shrink.
    let a = d.create(1, 10, 5).unwrap();
    d.key(K_LEFT, ALT | SHIFT);
    d.key(K_UP, ALT | SHIFT);
    assert_eq!((d.window(a).unwrap().w, d.window(a).unwrap().h), (10, 5));
    d.key(K_RIGHT, ALT | SHIFT);
    d.key(K_LEFT, ALT | SHIFT);
    assert_eq!(d.window(a).unwrap().w, MIN_W);
}

#[test]
fn pointer_routing() {
    let mut d = desk();
    let a = d.create(1, 100, 50).unwrap(); // frame 16,16, content from 19,40
    let b = d.create(2, 100, 50).unwrap(); // frame 40,40 on top, content from 43,64
    put(&mut d, a, 16, 16);
    put(&mut d, b, 40, 40);
    events(&mut d, a);
    events(&mut d, b);
    d.pointer(-1000, -1000, 0);
    // a's content under b's frame: b takes the press.
    d.pointer(60, 82, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.focus(), Some(b));
    assert!(events(&mut d, a).is_empty());
    assert_eq!(
        events(&mut d, b)[0],
        Event::Pointer {
            x: 17,
            y: 18,
            buttons: 1
        }
    );
    // A second button during a move is ignored: b moves, nobody gets pointer events.
    d.pointer(-10, -25, 1); // b's title bar at 50,57
    d.pointer(5, 0, 3);
    d.pointer(5, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!((d.window(b).unwrap().x, d.window(b).unwrap().y), (50, 40));
    assert!(events(&mut d, a).is_empty() && events(&mut d, b).is_empty());
    // A left press on a's left border focuses a and resizes it from the left only (GUI8).
    d.pointer(17 - d.ptr.0, 40 - d.ptr.1, 1);
    d.pointer(30, 30, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.focus(), Some(a));
    let w = d.window(a).unwrap();
    assert_eq!((w.x, w.y, w.w, w.h), (46, 16, 70, 50));
    assert_eq!(
        events(&mut d, a),
        [Event::Focus(true), Event::Resize { w: 70, h: 50 }]
    );
}

/// The wheel goes to the window under the pointer whatever has the focus, adds up in the
/// queue, reaches nobody over the panel or the background, and scrolls an open launcher
/// under the pointer (GUI9).
#[test]
fn wheel_routing() {
    let mut d = desk();
    let a = d.create(1, 100, 50).unwrap();
    let b = d.create(2, 100, 50).unwrap();
    put(&mut d, a, 16, 16);
    put(&mut d, b, 200, 200);
    events(&mut d, a);
    events(&mut d, b);
    d.pointer(-1000, -1000, 0);
    d.pointer(30, 50, 0); // a's content at 11,10; b has the focus
    events(&mut d, a);
    d.wheel(1);
    d.wheel(2);
    d.wheel(0);
    assert_eq!(
        events(&mut d, a),
        [Event::Wheel {
            x: 11,
            y: 10,
            dz: 3
        }]
    );
    assert!(events(&mut d, b).is_empty());
    assert_eq!(d.focus(), Some(b));
    assert_eq!(
        Event::Wheel {
            x: -1,
            y: 2,
            dz: -1
        }
        .record(),
        [
            6, 0, 0, 0, 255, 255, 255, 255, 2, 0, 0, 0, 255, 255, 255, 255
        ]
    );
    // Over the title bar the window still gets it, at a negative y.
    d.pointer(0, -15, 0);
    events(&mut d, a);
    d.wheel(-1);
    assert_eq!(
        events(&mut d, a),
        [Event::Wheel {
            x: 11,
            y: -5,
            dz: -1
        }]
    );
    // The background and the panel take none.
    d.pointer(400, 0, 0);
    d.wheel(1);
    d.pointer(0, 1000, 0);
    d.wheel(1);
    assert!(events(&mut d, a).is_empty() && events(&mut d, b).is_empty());
    // Forty applications in a drawer of four rows of six: the wheel scrolls it, even over
    // where a's content lies under the drawer; a gets nothing (GUI19).
    let apps: Vec<Vec<u8>> = (0..40u8).map(|i| vec![b'A' + i]).collect();
    d.set_apps(apps, false);
    d.key(u32::from(b' '), ALT);
    d.pointer(-1000, -1000, 0);
    d.pointer(10, 400, 0);
    d.wheel(1);
    assert_eq!(d.drawer.top(), 3);
    d.pointer(20, -350, 0);
    events(&mut d, a);
    d.wheel(1);
    assert_eq!(d.drawer.top(), 4, "the last row stops it");
    assert!(events(&mut d, a).is_empty());
    // A press held in a's content keeps the wheel on a over b; a move grab takes none.
    d.key(0x1B, 0);
    d.pointer(0, 0, 1); // a's content at 11,10
    d.pointer(200, 190, 1); // over b's content
    events(&mut d, a);
    events(&mut d, b);
    d.wheel(1);
    assert_eq!(
        events(&mut d, a),
        [Event::Wheel {
            x: 211,
            y: 200,
            dz: 1
        }]
    );
    assert!(events(&mut d, b).is_empty());
    d.pointer(0, 0, 0);
    d.pointer(-200, -215, 1); // a's title bar
    d.pointer(0, 0, 1);
    d.wheel(1);
    d.pointer(0, 0, 0);
    assert!(
        !events(&mut d, a)
            .iter()
            .any(|e| matches!(e, Event::Wheel { .. }))
    );
}

#[test]
fn focus_after_close_and_alt_tab_edges() {
    let mut d = desk();
    d.key(9, ALT);
    assert_eq!((d.popup(), d.focus()), (None, None));
    let a = d.create(1, 10, 10).unwrap();
    events(&mut d, a);
    d.scan(0x38);
    d.scan(0x0F);
    assert_eq!(d.switching, Some(a));
    d.scan(0xB8);
    assert_eq!((d.focus(), d.event(a)), (Some(a), None));
    let b = d.create(2, 10, 10).unwrap();
    let c = d.create(3, 10, 10).unwrap();
    events(&mut d, b);
    events(&mut d, c);
    d.close(a); // not focused: c keeps the focus
    assert_eq!((d.focus(), d.event(c)), (Some(c), None));
    d.close(c); // focused: the top of the stack left, b, takes it
    assert_eq!(
        (d.focus(), events(&mut d, b)),
        (Some(b), vec![Event::Focus(true)])
    );
}

/// Composing only the damaged areas after each change gives the same screen as composing
/// everything at the end, at scales 1 and 2; the pixels land where the geometry says.
#[test]
fn compose_damage_equals_full() {
    for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut d = Desk::new(w, h, scale);
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        let mut frames = 0;
        let mut step = |d: &mut Desk, s: &mut Surface| frames += d.compose(s).is_some() as u32;
        step(&mut d, &mut s);
        let a = d.create(1, 64, 32).unwrap();
        put(&mut d, a, 16, 16);
        let pattern: Vec<u32> = (0..64 * 32).map(|i| i * 0x0103).collect();
        d.draw(a, (0, 0, 64, 32), &pattern).unwrap();
        step(&mut d, &mut s);
        let b = d.create(2, 40, 40).unwrap();
        put(&mut d, b, 40, 40);
        d.draw(b, (0, 0, 40, 40), &vec![0x00_FF00; 1600]).unwrap();
        step(&mut d, &mut s);
        d.pointer(-1000, -1000, 0);
        d.pointer(25, 25, 1); // a's title bar, left of b
        d.pointer(92, -5, 1);
        d.pointer(0, 0, 0);
        step(&mut d, &mut s);
        switch(&mut d, ALT);
        d.key(K_DOWN, ALT | SHIFT);
        d.pointer(-1000, -1000, 0);
        step(&mut d, &mut s);
        assert_eq!(frames, 5);
        assert_eq!(d.compose(&mut s), None); // nothing damaged
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        let (hs, hf) = (s.hash(), f.hash());
        assert_eq!(hs, hf, "scale {scale}");
        // a's first content pixel and b's, on screen.
        let k = scale;
        let wa = d.window(a).unwrap();
        let (ax, ay) = ((wa.x + BORDER) as usize * k, (wa.y + TITLE) as usize * k);
        assert_eq!(s.get(ax + 2 * k, ay), pattern[2]);
        assert_eq!(s.get(ax + 2 * k + k - 1, ay + k - 1), pattern[2]);
        let wb = d.window(b).unwrap();
        let (bx, by) = ((wb.x + BORDER) as usize * k, (wb.y + TITLE) as usize * k);
        assert_eq!(s.get(bx, by), 0x00_FF00);
        // b has the focus (Alt+Tab), so its title bar is the focused colour, left of the
        // title and below the rounded corner.
        assert_eq!(d.focus(), Some(b));
        let bar = |w: &Window| (w.x as usize + 4) * k..(w.x as usize + 5) * k;
        let y = |w: &Window| (w.y + TITLE - 4) as usize * k;
        assert!(bar(wb).all(|x| s.get(x, y(wb)) == BAR_ON));
        assert!(bar(wa).all(|x| s.get(x, y(wa)) == IDLE_BAR));
        // The accent line under the focused title bar only.
        assert_eq!(
            s.get(bar(wb).start, (wb.y + TITLE - 1) as usize * k),
            ui::FOCUS
        );
        assert_eq!(
            s.get(bar(wa).start, (wa.y + TITLE - 1) as usize * k),
            IDLE_BAR
        );
        // The desk's gradient, right of the windows, and the panel.
        let row = h - PANEL as usize * k - 1;
        let desk = look::mix(DESK_TOP, DESK_BOTTOM, (row * 255 / h) as u8);
        assert_eq!(s.get(w - 1, row), desk);
        assert_eq!(s.get(w - 1, 0), DESK_TOP);
        assert_eq!(s.get(w - 1, h - 1), PANEL_BG, "the panel");
    }
}

fn names(v: &[&[u8]]) -> Vec<Vec<u8>> {
    v.iter().map(|n| n.to_vec()).collect()
}

/// A desk with the launcher's three applications and windows a (owner 1) and b (owner 2).
fn shell_desk() -> (Desk, usize, usize) {
    let mut d = desk();
    d.set_apps(names(&[b"Gone", b"Notes", b"Pad"]), false);
    let a = d.create(1, 40, 20).unwrap();
    let b = d.create(2, 40, 20).unwrap();
    events(&mut d, a);
    events(&mut d, b);
    (d, a, b)
}

#[test]
fn panel_clock() {
    let (mut d, _, b) = shell_desk();
    // Local midnight arrives an hour before UTC midnight.
    let midnight = 1_709_251_200 - 3600;
    let leap = Calendar::local(midnight - 1, 60).unwrap();
    d.set_clock(leap);
    d.key(u32::from(b'p'), ALT);
    // Left from Apps: Agent, Power (GUI20), the clock.
    d.key(K_LEFT, 0);
    d.key(K_LEFT, 0);
    d.key(K_LEFT, 0);
    d.key(u32::from(b' '), 0);
    assert_eq!(d.chrome(), Some(Chrome::Calendar));
    assert_eq!(
        (leap.month, leap.day, leap.days, leap.first),
        (2, 29, 29, 4)
    );
    d.damage = None;
    d.set_clock(leap);
    assert!(d.damage.is_none());
    d.set_clock(Calendar::local(midnight, 60).unwrap());
    assert_eq!(d.chrome(), Some(Chrome::Calendar));
    let march = d.clock.unwrap();
    assert_eq!(
        (march.month, march.day, march.days, march.first),
        (3, 1, 31, 5)
    );
    assert!(d.damage.is_some());
    d.key(0x1b, 0);
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
}

#[test]
fn first_clock_keeps_agent_selected() {
    let (mut d, _, _) = shell_desk();
    d.key(u32::from(b'p'), ALT);
    d.key(K_LEFT, 0);
    assert_eq!(d.chrome(), Some(Chrome::Panel(d.agent_index())));
    d.set_clock(Calendar::local(1_709_251_200, 0).unwrap());
    d.key(32, 0);
    assert_eq!(d.chrome(), Some(Chrome::Agent));
}

#[test]
fn panel_clock_with_overflow() {
    let mut d = desk();
    for i in 0..MAX_WINDOWS {
        d.create(i as u32, 40, 20).unwrap();
    }
    let before = d.layout().buttons;
    d.set_clock(Calendar::local(1_704_067_200, -30).unwrap());
    let layout = d.layout();
    assert!(layout.buttons < before);
    assert_eq!(layout.visible + 1, layout.buttons);
    let (more, _, mw, _) = d.element(layout.buttons).parts();
    let (clock, _, cw, _) = d.element(layout.buttons + 1).parts();
    assert!(more + mw <= clock && clock + cw <= d.element(d.agent_index()).parts().0);
    d.activate(layout.buttons);
    assert_eq!(d.chrome(), Some(Chrome::More));
    d.key(0x1b, 0);
    d.pointer(clock + 10 - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.chrome(), Some(Chrome::Calendar));
    let date = d.clock.unwrap();
    assert_eq!((date.year, date.month, date.day), (2023, 12, 31));
}

#[test]
fn engagement_needs_user_input() {
    let (mut d, a, b) = shell_desk();
    assert!(!d.engaged(), "a new window took the focus by itself");
    d.key(u32::from(b'x'), 0);
    assert!(d.engaged());
    let c = d.create(3, 40, 20).unwrap();
    assert!(!d.engaged() && d.focus() == Some(c));
    switch(&mut d, ALT | SHIFT); // focus to a: no input yet
    assert!(!d.engaged() && d.focus() == Some(a));
    let wb = d.window(b).map(|w| (w.x, w.y)).unwrap();
    d.pointer(-2000, -2000, 0);
    d.pointer(wb.0 + BORDER + 2, wb.1 + TITLE + 2, 0);
    assert!(!d.engaged(), "motion alone");
    d.pointer(0, 0, 1);
    assert!(d.engaged() && d.focus() == Some(b));
    d.pointer(0, 0, 0);
    d.key(u32::from(b'p'), ALT);
    assert!(!d.engaged());
    d.key(0x1B, 0);
    assert!(!d.engaged() && d.focus() == Some(b));
}

#[test]
fn launcher_keys() {
    let (mut d, a, b) = shell_desk();
    d.key(u32::from(b' '), ALT);
    assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Launcher), None));
    assert_eq!(events(&mut d, b), [Event::Focus(false)]);
    d.key(K_RIGHT, 0);
    d.key(K_RIGHT, 0);
    d.key(u32::from(b'\n'), 0);
    assert_eq!(d.take_launch().as_deref(), Some(&b"Pad"[..]));
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    assert_eq!(events(&mut d, b), [Event::Focus(true)]);
    // Each opening starts at the first tile, now the last launched; Esc and a second
    // Alt+Space close it.
    d.key(u32::from(b' '), ALT);
    d.key(u32::from(b'\n'), 0);
    assert_eq!(d.take_launch().as_deref(), Some(&b"Pad"[..]));
    d.key(u32::from(b' '), ALT);
    d.key(0x1B, 0);
    d.key(u32::from(b' '), ALT);
    d.key(u32::from(b' '), ALT);
    assert_eq!(
        (d.chrome(), d.focus(), d.take_launch()),
        (None, Some(b), None)
    );
    assert!(events(&mut d, a).is_empty());
    // The queue holds LAUNCH_MAX; one more is refused with a notice.
    for _ in 0..=LAUNCH_MAX {
        d.key(u32::from(b' '), ALT);
        d.key(u32::from(b'\n'), 0);
    }
    assert_eq!(d.next_launch(), Some(&b"Pad"[..]));
    assert_eq!(core::iter::from_fn(|| d.take_launch()).count(), LAUNCH_MAX);
    assert_eq!(d.notice(), b"launches are waiting");
    // No applications: the first tile is the system action Settings.
    d.set_apps(Vec::new(), false);
    d.key(u32::from(b' '), ALT);
    d.key(u32::from(b'\n'), 0);
    assert_eq!(d.take_launch().as_deref(), Some(&b"Settings"[..]));
    d.set_notice(&[b'x'; 100]);
    assert_eq!(d.notice().len(), NOTICE_MAX);
    // No bound below the scan's (GUI19).
    d.set_apps(vec![b"x".to_vec(); 40], false);
    assert_eq!(d.apps().len(), 40);
}

#[test]
fn panel_keys_agent_and_reverse_switching() {
    let (mut d, a, b) = shell_desk();
    d.key(u32::from(b'p'), ALT);
    assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Panel(0)), None));
    d.key(K_RIGHT, 0);
    assert_eq!(d.chrome(), Some(Chrome::Panel(1)));
    d.key(u32::from(b'\n'), 0); // task 1: window a, the first created
    assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
    // From the first element, Left wraps to the agent's button: elements Apps, a, b, Power,
    // Agent.
    d.key(u32::from(b'p'), ALT);
    d.key(K_LEFT, 0);
    assert_eq!(d.chrome(), Some(Chrome::Panel(4)));
    d.key(u32::from(b'\t'), SHIFT);
    assert_eq!(d.chrome(), Some(Chrome::Panel(3)));
    d.key(u32::from(b'\t'), 0);
    d.key(u32::from(b' '), 0);
    assert_eq!(d.chrome(), Some(Chrome::Agent));
    events(&mut d, a);
    events(&mut d, b);
    // The placeholder takes no key, and no key reaches a window.
    for k in [u32::from(b'x'), K_DOWN, u32::from(b'v')] {
        d.key(k, 0);
    }
    d.key(u32::from(b'v'), CTRL);
    assert_eq!(d.chrome(), Some(Chrome::Agent));
    assert!(events(&mut d, a).is_empty() && events(&mut d, b).is_empty());
    d.key(0x1B, 0);
    assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
    // From the panel, advance from its return window.
    d.key(u32::from(b'p'), ALT);
    switch(&mut d, ALT);
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    // Alt+Shift+Tab goes the other way.
    switch(&mut d, ALT | SHIFT);
    assert_eq!(d.focus(), Some(a));
    switch(&mut d, ALT | SHIFT);
    assert_eq!(d.focus(), Some(b));
    // The window to go back to closed meanwhile: the top window takes the focus.
    d.key(u32::from(b'p'), ALT);
    d.close(b);
    d.key(0x1B, 0);
    assert_eq!(d.focus(), Some(a));
    assert_eq!(d.tasks(), [(a, 1)]);
    // A focused task button whose window closes leaves the panel on `Agent`.
    let c = d.create(3, 40, 20).unwrap();
    d.key(u32::from(b'p'), ALT);
    d.key(K_RIGHT, 0);
    d.key(K_RIGHT, 0);
    assert_eq!(d.chrome(), Some(Chrome::Panel(2)));
    d.close(c);
    assert_eq!(d.chrome(), Some(Chrome::Panel(2)));
    d.key(K_LEFT, 0);
    d.close(a);
    assert_eq!(d.chrome(), Some(Chrome::Panel(1)));
    d.key(0x1B, 0);
    let a = d.create(1, 40, 20).unwrap();
    // No window: Esc leaves the shell with nobody focused.
    d.close(a);
    d.key(u32::from(b'p'), ALT);
    d.key(0x1B, 0);
    assert_eq!((d.chrome(), d.focus()), (None, None));
    switch(&mut d, ALT | SHIFT);
    assert_eq!(d.focus(), None);
}

#[test]
fn agent_opens_the_installed_panel() {
    let (mut d, a, _) = shell_desk();
    d.set_apps(names(&[b"AgentPanel", b"Notes"]), false);
    d.set_focus(Some(a));
    // By keyboard: Left from Apps wraps to `Agent`; its launch is queued, no area opens.
    d.key(u32::from(b'p'), ALT);
    d.key(K_LEFT, 0);
    d.key(u32::from(b'\n'), 0);
    assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
    assert_eq!(d.take_launch().as_deref(), Some(AGENT_PANEL));
    // By pointer, the same.
    d.pointer(-2000, -2000, 0);
    d.pointer(640 - 10, 480 - PANEL / 2, 0);
    d.pointer(0, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(
        (d.chrome(), d.take_launch().as_deref()),
        (None, Some(AGENT_PANEL))
    );
    // Removed again: the placeholder.
    d.set_apps(names(&[b"Notes"]), false);
    d.key(u32::from(b'p'), ALT);
    d.key(K_LEFT, 0);
    d.key(u32::from(b'\n'), 0);
    assert_eq!((d.chrome(), d.take_launch()), (Some(Chrome::Agent), None));
}

#[test]
fn task_button_limits() {
    let fit = |room| Tasks::fit(TASK_X + room + AGENT_W + 4, 4);
    let wide = fit(500);
    assert_eq!((wide.step, wide.visible), (104, 4));
    let exact = fit(320);
    assert_eq!((exact.step, exact.buttons, exact.visible), (80, 4, 4));
    let short = fit(319);
    assert_eq!((short.step, short.buttons, short.visible), (104, 3, 2));
    assert_eq!((fit(80).buttons, fit(80).visible), (1, 0));
    assert_eq!(fit(79).buttons, 0);
    assert_eq!(Tasks::fit(640, 0).buttons, 0);
}

#[test]
fn task_presses_stay_in_the_shell() {
    let (mut d, a, b) = shell_desk();
    let press = |d: &mut Desk, button| {
        d.pointer(TASK_X + 10 - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, button);
        d.pointer(0, 0, 0);
    };
    // The right button opens the task's context menu (GUI56); Esc gives the focus back.
    press(&mut d, 2);
    assert_eq!(d.chrome(), Some(Chrome::Menu));
    d.key(0x1B, 0);
    assert_eq!(d.focus(), Some(b));
    assert!(events(&mut d, a).is_empty());
    press(&mut d, 1);
    assert_eq!(d.focus(), Some(a));
    assert!(!d.engaged());
    events(&mut d, b);
    d.pointer(0, 0, 1);
    let w = d.window(b).unwrap();
    d.pointer(w.x + BORDER - d.ptr.0, w.y + TITLE - d.ptr.1, 1);
    d.pointer(0, 0, 0);
    assert_eq!(events(&mut d, b), [Event::Focus(true)]);
    assert!(d.window(a).unwrap().minimised());
    events(&mut d, a);
    press(&mut d, 4);
    assert_eq!(d.focus(), Some(b));
    assert_eq!(events(&mut d, a), [Event::Close]);
    assert!(d.window(a).unwrap().minimised());
    press(&mut d, 1);
    assert_eq!(d.focus(), Some(a));
    assert!(!d.window(a).unwrap().minimised());
    press(&mut d, 4);
    d.set_time(HANG_MS);
    press(&mut d, 4);
    assert_eq!(d.take_end(), Some(1));
}

#[test]
fn overflow_rows_follow_live_tasks() {
    // The status area (GUI18) takes its own room; the tasks keep 736 pixels' worth.
    let mut d = Desk::new(px(736 + POWER_W + 4 + STATUS_W), 480, 1);
    for i in 0..MAX_WINDOWS {
        d.create(i as u32, 40, 20).unwrap();
    }
    let layout = d.layout();
    assert_eq!((layout.buttons, layout.visible), (6, 5));
    let more = d.element(6).parts().0 + 10;
    let click = |d: &mut Desk, x, y, button| {
        d.pointer(x - d.ptr.0, y - d.ptr.1, button);
        d.pointer(0, 0, 0);
    };
    click(&mut d, more, 466, 1);
    assert_eq!((d.chrome(), d.focus()), (Some(Chrome::More), None));
    let (x, y, _, _) = d.popup().unwrap();
    d.set_title(5, b"Document").unwrap();
    d.pointer(x + 10 - d.ptr.0, y + HEADER + 8 - d.ptr.1, 0);
    d.wheel(1);
    // Selection is offscreen. Neither a title change nor the hung mark may
    // move the row under the stationary pointer back to the selection.
    d.set_title(8, b"Renamed").unwrap();
    d.request_close(9);
    d.set_time(HANG_MS);
    assert!(d.hung(9));
    click(&mut d, x + 10, y + HEADER + 8, 1);
    assert_eq!(d.focus(), Some(8));
    d.key(u32::from(b'p'), ALT);
    // Left wraps to Agent, then crosses Power and the indicators to More.
    for _ in 0..3 + INDICATORS.len() {
        d.key(K_LEFT, 0);
    }
    d.key(32, 0);
    assert_eq!(d.chrome(), Some(Chrome::More));
    d.key(K_DOWN, 0);
    d.key(32, 0);
    assert_eq!(d.focus(), Some(6));
    events(&mut d, 5);
    click(&mut d, more, 466, 1);
    click(&mut d, x + 10, y + HEADER + 8, 4);
    assert_eq!(events(&mut d, 5), [Event::Close]);
    assert_eq!(d.focus(), Some(6));
    click(&mut d, more, 466, 1);
    d.close(5);
    assert_eq!(d.chrome(), None);
    assert_eq!(d.tasks()[5].1, 7);
}

#[test]
fn notice_reflows_full_panel() {
    let mut d = Desk::new(px(736 + POWER_W + 4 + STATUS_W), 480, 1);
    for i in 0..MAX_WINDOWS {
        d.create(i as u32, 40, 20).unwrap();
    }
    d.set_chrome(Some(Chrome::Panel(6)));
    let notice = b"launch Gone failed: not installed";
    d.set_notice(notice);
    assert_eq!(d.chrome(), Some(Chrome::Panel(d.layout().buttons)));
    d.key(27, 0);
    let Tasks {
        buttons,
        step,
        visible,
    } = d.layout();
    assert!(visible > 0 && visible + 1 == buttons && step >= TASK_MIN);
    let end = d.element(buttons + 1).parts().0;
    assert!(end >= TASK_X + buttons as i64 * step);
    d.activate(buttons);
    d.key(32, 0);
    assert_eq!(d.focus(), Some(visible));
    d.set_chrome(Some(Chrome::Panel(0)));
    d.key(K_LEFT, 0);
    let agent = buttons + 3 + INDICATORS.len();
    assert_eq!(d.chrome(), Some(Chrome::Panel(agent)));
    for _ in 0..2 + INDICATORS.len() {
        d.key(K_LEFT, 0);
    }
    d.key(32, 0);
    assert_eq!(d.chrome(), Some(Chrome::Alerts));
    d.key(27, 0);
    assert_eq!(d.focus(), Some(visible));
    let mut d = desk();
    // Apps, Power and Agent: the notice's Alerts button keeps Agent selected.
    d.set_chrome(Some(Chrome::Panel(2)));
    d.set_notice(notice);
    d.key(32, 0);
    assert_eq!(d.chrome(), Some(Chrome::Agent));
}

#[test]
fn alert_preserves_panel_pointer_targets() {
    for (pending, agent) in [(false, false), (true, false), (true, true)] {
        let mut d = desk();
        for i in 0..MAX_WINDOWS {
            d.create(i as u32, 40, 20).unwrap();
        }
        let click = |d: &mut Desk, x, button| {
            d.pointer(x - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, button);
            d.pointer(0, 0, 0);
        };
        let more = d.element(d.layout().buttons).parts().0 + 30;
        click(&mut d, more, 1);
        assert_eq!(d.chrome(), Some(Chrome::More));
        if pending {
            d.set_notice(b"Background");
        }
        let x = if agent { d.w - 20 } else { more };
        click(&mut d, x, 1);
        assert_eq!(d.chrome(), agent.then_some(Chrome::Agent));
        assert_eq!(d.alerts_button(), pending);
    }
}

#[test]
fn alert_reflow_keeps_clock_and_agent_clicks() {
    // At 956 and the status area both layouts fit six buttons. Alerts shifts the clock and
    // Agent indices.
    let w = 956 + POWER_W + 4 + STATUS_W;
    for (x, expected) in [(w - 20, Chrome::Agent), (w - 140, Chrome::Calendar)] {
        let mut d = Desk::new(px(w), 600, 1);
        d.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
        for i in 0..MAX_WINDOWS {
            d.create(i as u32, 40, 20).unwrap();
        }
        d.activate(d.layout().buttons);
        assert_eq!(d.chrome(), Some(Chrome::More));
        let agent = d.agent_index();
        d.set_notice(b"Background");
        d.pointer(x - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.agent_index(), agent + 1);
        assert_eq!(d.chrome(), Some(expected));
    }
}

#[test]
fn alert_middle_click_closes_the_displayed_task() {
    // The 640 desk of this test before the Power button took its 28 pixels (GUI20).
    let mut d = Desk::new(640 + POWER_W as usize + 4, 480, 1);
    for i in 0..MAX_WINDOWS {
        d.create(i as u32, 40, 20).unwrap();
    }
    d.activate(d.layout().buttons);
    d.set_notice(b"Background");
    // After the panel reflows this edge belongs to the previous task.
    let x = d.element(4).parts().0 + 1;
    let tasks = d.tasks();
    let (previous, target) = (tasks[2].0, tasks[3].0);
    events(&mut d, previous);
    events(&mut d, target);
    d.pointer(x - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 4);
    d.pointer(0, 0, 0);
    assert_eq!(d.chrome(), None);
    assert_eq!(events(&mut d, target), [Event::Close]);
    assert!(events(&mut d, previous).is_empty());
}

#[test]
fn alert_does_not_retarget_more() {
    let mut d = desk();
    for i in 0..MAX_WINDOWS {
        d.create(i as u32, 40, 20).unwrap();
    }
    d.activate(d.layout().buttons);
    d.key(K_DOWN, 0);
    let selected = d.tasks()[d.layout().visible + 1].0;
    let popup = d.popup();
    d.notify(&mut NoticeRate::default(), b"Background", b"Done")
        .unwrap();
    assert_eq!((d.chrome(), d.focus()), (Some(Chrome::More), None));
    assert_eq!(d.popup(), popup);
    assert!(!d.alerts_button());
    d.key(32, 0);
    assert_eq!(d.focus(), Some(selected));
    assert!(d.alerts_button());
    d.activate(d.layout().buttons);
    assert!(d.alerts_button());
    d.key(32, 0);
    assert_eq!(d.focus(), Some(d.tasks()[d.layout().visible].0));
}

#[test]
fn alert_live_clock_leaves_room_for_more() {
    let mut d = desk();
    d.set_live_session(true);
    d.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
    for i in 0..MAX_WINDOWS {
        d.create(i as u32, 40, 20).unwrap();
    }
    d.set_notice(b"Background");
    assert_eq!(d.live_warning(), b"Live: changes lost");
    let layout = d.layout();
    assert_eq!(layout.buttons, layout.visible + 1);
    let (x, _, w, _) = d.element(layout.buttons).parts();
    let alerts = d.element(layout.buttons + 1).parts().0;
    let (last, _, width, _) = d.workspace_button(4).parts();
    assert!(x + w <= d.workspace_button(1).parts().0);
    assert!(last + width + d.live_warning().len() as i64 * look::CELL <= alerts);
    d.activate(layout.buttons);
    assert_eq!(d.chrome(), Some(Chrome::More));
}

#[test]
fn alert_live_warning_survives_expiry_and_silence() {
    for live in [false, true] {
        let mut d = Desk::new(736, 480, 1);
        d.set_live_session(live);
        let mut px = vec![0; 736 * 480];
        let mut s = Surface::new(736, 480, 736, true, &mut px).unwrap();
        d.set_notice(b"Ordinary");
        d.set_time(TOAST_MS);
        for muted in [false, true] {
            if muted {
                d.silence();
                d.set_notice(b"Silent");
            }
            d.compose(&mut s).unwrap();
            let x = 736 - AGENT_W as usize - 76 - 8 - LIVE_WARNING.len() * 8;
            for (i, &byte) in LIVE_WARNING.iter().enumerate() {
                let ink = (458..474).any(|y| (0..8).any(|j| s.get(x + 8 * i + j, y) == ui::FG));
                if live || x + 8 * i < d.workspace_button(1).parts().0 as usize {
                    assert_eq!(ink, live && byte != b' ', "warning cell {i}");
                }
            }
            assert_eq!(d.history.len(), 1 + usize::from(muted));
        }
    }
}

#[test]
fn a_lasting_alert_outlives_the_startup_and_later_ones() {
    let mut d = desk();
    d.set_notice(b"Early");
    d.post_lasting(b"USB input", b"Off: no controller");
    d.start_toasts();
    d.set_time(100 * TOAST_MS);
    let shown = |d: &Desk| {
        d.history
            .iter()
            .map(|n| d.now < n.until)
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&d), [true, false]);
    d.set_notice(b"Later");
    assert_eq!(shown(&d), [true, true, false]);
    // The newer card expires; the lasting one, in the second row, is still drawn.
    d.set_time(102 * TOAST_MS);
    assert_eq!(shown(&d), [false, true, false]);
    let mut px = vec![0; 640 * 480];
    let mut s = Surface::new(640, 480, 640, true, &mut px).unwrap();
    d.compose(&mut s).unwrap();
    let (x, y, _, room) = d.toast_area();
    // Pixels of the first line of a card's text.
    let ink = |row: i64| {
        let top = y + room - (row + 1) * ALERT_ROW + 3 + LINE;
        let all = (0..480i32).flat_map(|py| (0..640i32).map(move |px| (px, py)));
        all.filter(|&(px, py)| {
            (x + 10..x + 154).contains(&px.into()) && (top..top + LINE).contains(&py.into())
        })
        .filter(|&(px, py)| s.get(px.unsigned_abs() as usize, py.unsigned_abs() as usize) == ui::FG)
        .count()
    };
    assert!(ink(0) == 0 && ink(1) > 50 && ink(2) == 0);
}

#[test]
fn alert_startup_lifetime_and_rate_are_independent() {
    let mut d = desk();
    let mut rate = NoticeRate::default();
    d.notify(&mut rate, b"Early", b"Ready").unwrap();
    d.set_time(9000);
    d.start_toasts();
    assert_eq!(d.history[0].until, 14000);
    d.set_time(9100);
    d.notify(&mut rate, b"Later", b"Done").unwrap();
    assert_eq!(d.history[0].until, 14100);
    assert_eq!(d.history[1].until, 14000);
    let mut px = vec![0; 640 * 480];
    let mut s = Surface::new(640, 480, 640, true, &mut px).unwrap();
    d.compose(&mut s);
    let both = s.hash();
    d.set_time(13999);
    assert!(d.compose(&mut s).is_none());
    d.set_time(14000);
    d.compose(&mut s).unwrap();
    assert_ne!(s.hash(), both);
    let one = s.hash();
    d.set_time(14100);
    d.compose(&mut s).unwrap();
    assert_ne!(s.hash(), one);

    let mut d = desk();
    d.set_notice(b"Dismissed");
    d.silence();
    d.set_notice(b"Muted");
    d.set_time(9000);
    d.start_toasts();
    assert!(d.history.iter().all(|n| n.until == 0));
}

#[test]
fn alert_fault_history_draws_the_last_name_byte() {
    let mut name = [b'A'; crate::app::NAME_MAX];
    let mut d = desk();
    assert_eq!(
        d.notify(&mut NoticeRate::default(), &name, b"x"),
        Err(E_INVAL)
    );
    let mut px = vec![0; 640 * 480];
    let mut s = Surface::new(640, 480, 640, true, &mut px).unwrap();
    let mut render = |last| {
        *name.last_mut().unwrap() = last;
        crate::app::name(&name).unwrap();
        let mut d = desk();
        d.post(&name, b"Fault 14: page fault");
        assert_eq!(d.history[0].title, name);
        d.set_chrome(Some(Chrome::Alerts));
        d.compose(&mut s);
        s.hash()
    };
    assert_ne!(render(b'X'), render(b'Y'));
}

#[test]
fn alert_wrap_keeps_the_last_byte() {
    let message = b"launch Gone failed: not installed";
    assert_eq!(alert_lines(message), (message.as_slice(), &[][..]));
    let (a, b) = alert_lines(b"Another notification has just arrived");
    assert_eq!(a, b"Another notification has just");
    assert_eq!(b, b"arrived");
    let mut full = [b'x'; NOTICE_MAX];
    full[5] = b' ';
    assert_eq!(alert_lines(&full), full.split_at(ALERT_COLS));
}

#[test]
fn calendar_keeps_background_toasts_readable() {
    for scale in [1, 2] {
        let (w, h) = (640 * scale, 480 * scale);
        let mut d = Desk::new(w, h, scale);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        d.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
        d.set_notice(b"Earlier");
        d.set_time(TOAST_MS);
        d.set_chrome(Some(Chrome::Calendar));
        d.compose(&mut s).unwrap();
        let idle = s.hash();
        for title in [b"One", b"Two", b"End"] {
            d.post(title, &[b'X'; NOTICE_MAX]);
        }
        d.compose(&mut s).unwrap();
        assert_eq!(d.chrome(), Some(Chrome::Calendar));
        let open = s.hash();
        let stack = |s: &Surface, bottom: i64| {
            let mut pixels = Vec::new();
            for y in (bottom - 3 * ALERT_ROW) as usize * scale..bottom as usize * scale {
                for x in w - 308 * scale..w - 6 * scale {
                    // The gaps between cards expose a position-dependent gradient.
                    pixels.push(matches!(s.get(x, y), ui::FOCUS | ui::FG));
                }
            }
            pixels
        };
        let (_, y, _, height) = d.toast_area();
        let raised = stack(&s, y + height);
        d.key(27, 0);
        d.compose(&mut s).unwrap();
        let normal = stack(&s, 480 - PANEL - 6);
        assert!(normal.iter().any(|&ink| ink));
        assert!(
            raised == normal,
            "calendar obscured toast pixels at scale {scale}"
        );
        let restored = s.hash();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut s).unwrap();
        assert_eq!(s.hash(), restored);
        d.set_chrome(Some(Chrome::Calendar));
        d.compose(&mut s).unwrap();
        assert_eq!(s.hash(), open);
        d.set_time(2 * TOAST_MS - 1);
        d.compose(&mut s);
        assert_eq!(s.hash(), open);
        d.set_time(2 * TOAST_MS);
        d.compose(&mut s).unwrap();
        assert_eq!(s.hash(), idle);
        assert_eq!(d.chrome(), Some(Chrome::Calendar));
        assert_eq!(d.history.len(), 4);
    }
    let mut short = Desk::new(640, 360, 1);
    short.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
    short.set_chrome(Some(Chrome::Calendar));
    let (x, y, width, _) = short.toast_area();
    assert!(x >= 0 && y >= 0 && x + width <= short.popup().unwrap().0);
}

#[test]
fn alerts_pointer_and_expiry_redraw() {
    for scale in [1, 2] {
        let (w, h) = (640 * scale, 480 * scale);
        let mut d = Desk::new(w, h, scale);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        d.compose(&mut s);
        for _ in 0..12 {
            d.set_notice(b"Older");
        }
        d.compose(&mut s).unwrap();
        d.pointer(530 - d.ptr.0, 466 - d.ptr.1, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.chrome(), Some(Chrome::Alerts));
        let (x, y, _, _) = d.popup().unwrap();
        d.pointer(x + 220 - d.ptr.0, y + 14 - d.ptr.1, 0);
        d.wheel(1);
        assert!(d.first_alert > 0);
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
        assert!(d.quiet);
        d.key(32, 0);
        d.key(27, 0);
        d.compose(&mut s).unwrap();
        let idle = s.hash();
        d.set_notice(b"Here");
        d.compose(&mut s).unwrap();
        assert_ne!(idle, s.hash());
        d.set_time(5000);
        d.compose(&mut s).unwrap();
        assert_eq!(idle, s.hash());
    }
}

#[test]
fn alerts_rate_history_and_silence() {
    let mut d = desk();
    let mut a = NoticeRate::default();
    let mut b = NoticeRate::default();
    assert_eq!(d.notify(&mut a, b"x", b""), Err(E_INVAL));
    assert_eq!(d.notify(&mut a, &[b'y'; 32], &[b'x'; 64]), Ok(()));
    d.set_time(999);
    assert_eq!(d.notify(&mut a, b"a", b"x"), Err(E_LIMIT));
    assert_eq!(d.notify(&mut b, b"b", b"x"), Ok(()));
    d.set_time(1000);
    assert_eq!(d.notify(&mut a, b"a", b"x"), Ok(()));
    for i in 0..40 {
        d.set_notice(&[b'A' + i]);
    }
    assert_eq!(d.history.len(), 32);
    assert_eq!(d.history[31].body, b"I");
    d.set_chrome(Some(Chrome::Alerts));
    for _ in 0..40 {
        d.key(K_DOWN, 0);
    }
    assert_eq!(d.first_alert + d.alert_rows(), 32);
    d.key(32, 0);
    d.set_notice(b"quiet");
    assert_eq!(d.notice(), b"quiet");
    assert!(d.history.iter().all(|n| n.until == 0));
    d.key(32, 0);
    d.set_notice(b"visible");
    assert_eq!(d.history[0].until, 6000);
    d.damage = None;
    d.set_time(5999);
    assert!(d.damage.is_none());
    d.set_time(6000);
    assert!(d.damage.is_some());
}

#[test]
fn alert_33_drops_only_the_oldest() {
    let mut d = desk();
    for i in 0..32 {
        d.set_notice(&[b'A' + i]);
    }
    assert_eq!(
        (d.history.len(), d.history[31].body.as_slice()),
        (32, &b"A"[..])
    );
    let kept: Vec<Vec<u8>> = d.history.iter().take(31).map(|n| n.body.clone()).collect();
    let mut rate = NoticeRate::default();
    assert_eq!(d.notify(&mut rate, b"App", b"newest"), Ok(()));
    assert_eq!(d.history.len(), 32);
    assert_eq!(
        (d.history[0].title.as_slice(), d.notice()),
        (&b"App"[..], &b"newest"[..])
    );
    assert!(d.history.iter().skip(1).map(|n| &n.body).eq(kept.iter()));
}

#[test]
fn alert_refusals_leave_history_and_rate_alone() {
    let mut d = desk();
    let mut rate = NoticeRate::default();
    for (title, body) in [
        (&[b'a'; NOTICE_TITLE + 1][..], &b"x"[..]),
        (b"x", &[b'a'; NOTICE_MAX + 1]),
        (b"", b"x"),
        (b"x", b""),
        (b"x\n", b"x"),
        (b"x", b"\x7f"),
    ] {
        assert_eq!(d.notify(&mut rate, title, body), Err(E_INVAL));
    }
    assert!(d.history.is_empty());
    d.set_time(10);
    assert_eq!(d.notify(&mut rate, b"x", b"first"), Ok(()));
    // A refusal does not restart the second.
    for (ms, want) in [
        (1009, Err(E_LIMIT)),
        (1010, Ok(())),
        (1011, Err(E_LIMIT)),
        (2500, Ok(())),
    ] {
        d.set_time(ms);
        assert_eq!(d.notify(&mut rate, b"x", b"next"), want, "{ms}");
    }
    assert_eq!(d.history.len(), 3);
}

#[test]
fn alerts_keep_focus_and_stay_hidden_when_silenced() {
    let (w, h) = (640, 480);
    let mut d = desk();
    let mut px = vec![0; w * h];
    let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
    let slot = d.create(1, 40, 20).unwrap();
    d.set_focus(Some(slot));
    d.set_notice(b"launch Gone failed");
    assert_eq!(d.history[0].title, b"Shell");
    assert_eq!((d.focus(), d.chrome()), (Some(slot), None));
    d.set_chrome(Some(Chrome::Launcher));
    d.post(b"Crasher", b"Fault 14: page fault");
    assert_eq!(d.chrome(), Some(Chrome::Launcher));
    d.set_chrome(None);
    assert_eq!(d.focus(), Some(slot));
    d.silence();
    d.compose(&mut s);
    let muted = s.hash();
    d.set_notice(b"unseen");
    d.compose(&mut s);
    assert_eq!((muted, d.history.len()), (s.hash(), 3));
    d.silence();
    d.set_notice(b"seen");
    d.compose(&mut s);
    assert_ne!(muted, s.hash());
}

#[test]
fn content_owns_chord_until_release_or_cancellation() {
    for (first, second) in [(2, 1), (4, 1), (1, 4)] {
        let (mut d, a, b) = shell_desk();
        put(&mut d, b, 16, 16);
        d.pointer(25 - d.ptr.0, 45 - d.ptr.1, first);
        d.pointer(TASK_X + 10 - d.ptr.0, 466 - d.ptr.1, first | second);
        d.pointer(0, 0, first);
        d.pointer(0, 0, 0);
        let buttons: Vec<_> = events(&mut d, b)
            .into_iter()
            .filter_map(|e| match e {
                Event::Pointer { buttons, .. } => Some(buttons),
                _ => None,
            })
            .collect();
        assert_eq!(buttons, [first, first | second, first, 0]);
        assert_eq!(d.focus(), Some(b));
        assert!(events(&mut d, a).is_empty());

        d.pointer(25 - d.ptr.0, 45 - d.ptr.1, first);
        d.key(K_DOWN, SUPER);
        assert!(events(&mut d, b).contains(&Event::Pointer {
            x: 6,
            y: 5,
            buttons: 0
        }));
        events(&mut d, a);
        d.pointer(TASK_X + 10 - d.ptr.0, 466 - d.ptr.1, first | second);
        d.pointer(0, 0, 0);
        assert!(events(&mut d, a).is_empty());
        assert_eq!(d.focus(), Some(a));

        put(&mut d, a, 16, 16);
        d.pointer(25 - d.ptr.0, 45 - d.ptr.1, first);
        d.close(a);
        let replacement = d.create(3, 40, 20).unwrap();
        assert_eq!(replacement, a);
        put(&mut d, replacement, 16, 16);
        events(&mut d, replacement);
        d.pointer(0, 0, first | second);
        d.pointer(0, 0, 0);
        assert!(events(&mut d, replacement).is_empty());
    }
}

#[test]
fn task_titles_clip_at_both_scales() {
    for k in [1, 2] {
        let (w, h) = (640 * k, 480 * k);
        let mut d = Desk::new(w, h, k);
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        for i in 0..7 {
            d.create(i, 40, 20).unwrap();
        }
        let mut pixels = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut pixels).unwrap();
        let panel = |s: &Surface| {
            (h - PANEL as usize * k..h)
                .flat_map(|y| (0..w).map(move |x| s.get(x, y)))
                .collect::<Vec<_>>()
        };
        d.compose(&mut s);
        let before = panel(&s);
        d.set_title(0, &[b'W'; TITLE_MAX]).unwrap();
        d.compose(&mut s);
        let after = panel(&s);
        assert_ne!(before, after);
        let (x, _, width, _) = d.element(1).parts();
        for (i, pixel) in after.iter().enumerate() {
            if !(x..x + width).contains(&((i % w / k) as i64)) {
                assert_eq!(*pixel, before[i]);
            }
        }
        d.set_title(0, b"WWWWWWWWWWWWWWWWWWWWdifferent").unwrap();
        d.compose(&mut s);
        assert_eq!(after, panel(&s));
        d.activate(6);
        d.compose(&mut s);
        let open = s.hash();
        d.set_title(5, b"Changed").unwrap();
        d.compose(&mut s);
        assert_ne!(s.hash(), open);
        d.close(5);
        d.compose(&mut s);
        let closed = s.hash();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut s);
        assert_eq!(s.hash(), closed);
    }
}

#[test]
fn panel_and_popup_pointer() {
    let (mut d, a, b) = shell_desk();
    let y = 480 - PANEL / 2;
    let to = |d: &mut Desk, x: i64, y: i64, buttons: u32| {
        d.pointer(-2000, -2000, buttons);
        d.pointer(x, y, buttons);
    };
    let click = |d: &mut Desk, x: i64, y: i64| {
        to(d, x, y, 0);
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
    };
    click(&mut d, TASK_X + 10, y); // task a
    assert_eq!(d.focus(), Some(a));
    click(&mut d, TASK_X + TASK_W + 10, y); // task b
    assert_eq!(d.focus(), Some(b));
    click(&mut d, 10, y); // Apps
    assert_eq!(d.chrome(), Some(Chrome::Launcher));
    click(&mut d, 10, y); // Apps again closes it
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    click(&mut d, 10, y);
    let (gx, ..) = drawer::grid(640, 480 - PANEL);
    click(&mut d, gx + drawer::TILE_W + 10, drawer::GRID_Y + 10); // tile 1
    assert_eq!(d.take_launch().as_deref(), Some(&b"Notes"[..]));
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    click(&mut d, 640 - 10, y); // Agent
    assert_eq!(d.chrome(), Some(Chrome::Agent));
    let (px, py, _, _) = d.popup().unwrap();
    click(&mut d, px + 5, py + 5); // inside, not on Close
    assert_eq!(d.chrome(), Some(Chrome::Agent));
    click(&mut d, px + 10, py + AGENT_BOX.1 - 10); // Close
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    // A press beside the tiles closes the drawer and reaches no window under it (GUI19).
    click(&mut d, 10, y);
    let (ax, ay) = d.window(a).map(|w| (w.x, w.y)).unwrap();
    click(&mut d, ax + BORDER + 2, ay + TITLE + 2);
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    click(&mut d, ax + BORDER + 2, ay + TITLE + 2);
    assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
    // A window moved down stops with its title bar above the panel, and the pointer over
    // the panel sends it nothing.
    for _ in 0..80 {
        d.key(K_DOWN, ALT);
    }
    let (ax, ay) = d.window(a).map(|w| (w.x, w.y)).unwrap();
    assert_eq!(ay, 480 - PANEL - TITLE);
    events(&mut d, a);
    to(&mut d, ax + BORDER + 2, 480 - PANEL + 2, 0);
    assert!(events(&mut d, a).is_empty());
}

#[test]
fn shell_composition() {
    let (w, h) = (640, 480);
    let mut px = vec![0; w * h];
    let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
    let (mut d, a, b) = shell_desk();
    d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
    d.compose(&mut s);
    // The panel: its background, the focused task's bar, the Apps and Agent outlines.
    for n in 1..=4 {
        let x = d.workspace_button(n).parts().0 as usize;
        let y = h - PANEL as usize;
        let bg = s.get(x + 3, y + 6);
        assert!(
            (6..22).any(|dy| (5..16).any(|dx| s.get(x + dx, y + dy) != bg)),
            "blank workspace {n}"
        );
    }
    assert_eq!(
        s.get(TASK_X as usize + 3 * TASK_W as usize, 480 - 1),
        PANEL_BG
    );
    let bar = (480 - 3) as usize;
    let tb = TASK_X as usize + TASK_W as usize + 12;
    assert_eq!(s.get(tb, bar), ui::FOCUS, "b's task has the focus bar");
    assert_ne!(s.get(TASK_X as usize + 12, bar), ui::FOCUS);
    let middle = 480 - usize::try_from(PANEL).unwrap() / 2;
    assert_eq!(s.get(4, middle), PANEL_BG);
    assert!((8..56).any(|x| s.get(x, middle) != PANEL_BG));
    // The focused window's frame is lighter, the other's is not.
    let (wa, wb) = (d.window(a).unwrap(), d.window(b).unwrap());
    let frame = |w: &Window| (w.x as usize + 1, (w.y + TITLE + 2) as usize);
    let (fa, fb) = (frame(wa), frame(wb));
    assert_eq!(s.get(fb.0, fb.1), FRAME_ON);
    assert_eq!(s.get(fa.0, fa.1), FRAME);
    // With the drawer open, the panel's damage equals a full composition.
    d.key(u32::from(b' '), ALT);
    d.key(K_RIGHT, 0);
    d.set_notice(b"launch Gone failed: not installed");
    d.compose(&mut s);
    let (lx, ly, _, lh) = d.popup().unwrap();
    assert_eq!(s.get(lx as usize + 10, (ly + lh - 1) as usize), ui::BG);
    let mut fresh = vec![0; w * h];
    let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
    d.damage((0, 0, d.w, d.h));
    d.compose(&mut f).unwrap();
    assert_eq!(s.hash(), f.hash());
    // Closing it redraws what was under it.
    d.key(0x1B, 0);
    d.compose(&mut s);
    d.damage((0, 0, d.w, d.h));
    d.compose(&mut f).unwrap();
    assert_eq!(s.hash(), f.hash());
    assert_eq!(
        s.get(lx as usize + 1, (ly + lh - 1) as usize),
        look::mix(DESK_TOP, DESK_BOTTOM, ((ly + lh - 1) * 255 / 480) as u8)
    );
}

#[test]
fn titles() {
    let mut d = desk();
    let a = d.create(1, 100, 50).unwrap();
    let b = d.create(2, 100, 50).unwrap();
    let mut buf = [0; 32];
    assert_eq!(d.window(a).unwrap().shown(&mut buf), b"win 1 proc 1");
    let (w, h) = (640, 480);
    let mut px = vec![0; w * h];
    let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
    d.compose(&mut s).unwrap();
    let before = s.hash();
    assert_eq!(d.set_title(a, b"Term"), Ok(()));
    assert_eq!(d.window(a).unwrap().shown(&mut buf), b"Term");
    // The frame and the task button are drawn again, and they differ.
    d.compose(&mut s).unwrap();
    assert_ne!(s.hash(), before);
    let long = [b'x'; TITLE_MAX + 1];
    for bad in [&b""[..], &long, b"a\nb", b"caf\xC3\xA9", b"\x7F", b"\0"] {
        assert_eq!(d.set_title(a, bad), Err(E_INVAL));
    }
    assert_eq!(d.window(a).unwrap().title, b"Term"); // unchanged
    assert!(d.compose(&mut s).is_none()); // and nothing to draw
    assert_eq!(d.set_title(b, &long[..TITLE_MAX]), Ok(()));
    assert_eq!(d.window(b).unwrap().title.len(), TITLE_MAX);
    // A free slot or one past the desk.
    assert_eq!(d.set_title(2, b"x"), Err(E_INVAL));
    assert_eq!(d.set_title(MAX_WINDOWS, b"x"), Err(E_INVAL));
    // A redraw of the whole screen shows the same: the damage covered every change.
    d.compose(&mut s).unwrap();
    let mut fresh = vec![0; w * h];
    let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
    d.damage((0, 0, d.w, d.h));
    d.compose(&mut f).unwrap();
    assert_eq!(s.hash(), f.hash());
}

/// Super+W, Alt+F4 and the close button queue `Close` for the window, which stays open
/// (GUI3); one close request waits at a time and a full queue keeps it.
#[test]
fn close_requests() {
    let mut k = Keys::default();
    let got: Vec<_> = [0x38, 0x3E, 0xBE, 0xB8, 0xE0, 0x3E, 0x3E]
        .iter()
        .flat_map(|&b| k.scan(b))
        .collect();
    assert_eq!(got, [(K_F4, ALT), (K_F4, 0)]); // an extended 0x3E is no F4
    let (mut d, a, b) = shell_desk();
    d.key(u32::from(b'w'), SUPER);
    d.key(K_F4, ALT);
    d.key(K_F4, 0);
    d.key(u32::from(b'W'), SUPER | SHIFT);
    // The two requests wait as one.
    assert_eq!(
        events(&mut d, b),
        [
            Event::Close,
            Event::Key {
                code: K_F4,
                mods: 0
            },
            Event::Key {
                code: u32::from(b'W'),
                mods: SUPER | SHIFT
            }
        ]
    );
    assert_eq!(d.stack().count(), 2);
    // With the launcher open no window has the focus, and nobody gets the request.
    d.key(u32::from(b' '), SUPER);
    d.key(u32::from(b'w'), SUPER);
    assert_eq!(d.chrome(), Some(Chrome::Launcher));
    d.key(0x1B, 0);
    events(&mut d, b);
    assert!(events(&mut d, a).is_empty());
    // A click on a's close button, where b does not cover it: a takes the focus and the
    // request, and the press grabs nothing.
    put(&mut d, a, 200, 16);
    put(&mut d, b, 16, 200);
    // A frame of 46 has no button: all of its title bar moves it.
    assert_eq!(d.window(a).unwrap().close_box(), None);
    d.pointer(-1000, -1000, 0);
    d.pointer(200 + 40, 20, 1);
    d.pointer(0, 0, 0);
    assert_eq!(events(&mut d, a), [Event::Focus(true)]);
    d.resize(a, 100, 20);
    events(&mut d, a);
    let (x, y, _, _) = d.window(a).unwrap().close_box().unwrap();
    switch(&mut d, ALT); // b takes the focus again
    events(&mut d, b);
    events(&mut d, a);
    d.pointer(-1000, -1000, 0);
    d.pointer(x + 2, y + 2, 1);
    d.pointer(30, 30, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.focus(), Some(a));
    assert_eq!(events(&mut d, a), [Event::Focus(true), Event::Close]);
    assert_eq!(d.window(a).unwrap().x, 200);
    // Left of the buttons the title bar still moves the window.
    let at = d.ptr;
    d.pointer(x - 2 * CLOSE - 4 - at.0, y + 2 - at.1, 1);
    d.pointer(-10, 0, 0);
    assert_eq!(d.window(a).unwrap().x, 190);
    assert!(events(&mut d, a).is_empty());
    // Repeated requests and a full queue.
    for _ in 0..QUEUE {
        d.key(u32::from(b'k'), 0);
    }
    d.key(u32::from(b'w'), SUPER);
    d.key(K_F4, ALT);
    let got = events(&mut d, a);
    assert_eq!((got.len(), got.last()), (QUEUE, Some(&Event::Close)));
    assert_eq!(got.iter().filter(|e| **e == Event::Close).count(), 1);
}

/// GUI4: a `Close` left unread for `HANG_MS` marks the window not responding, from the first
/// request on, not the last; reading it ends the mark; a request to a marked window, by key
/// or button, queues its owner to be ended once and no new `Close`. The title bar and the
/// task button show the mark, and composition by damage equals a full one at scales 1 and 2.
#[test]
fn force_close() {
    for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut d = Desk::new(w, h, scale);
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        let b = d.create(2, 100, 50).unwrap();
        let a = d.create(1, 200, 50).unwrap();
        put(&mut d, b, 16, 200);
        put(&mut d, a, 16, 16);
        d.set_time(1000);
        events(&mut d, a);
        d.key(u32::from(b'w'), SUPER);
        d.set_time(3000);
        d.key(K_F4, ALT); // replaces the request, keeps its time
        d.set_time(1000 + HANG_MS - 1);
        assert!(!d.hung(a));
        d.compose(&mut s).unwrap();
        let before = s.hash();
        d.set_time(1000 + HANG_MS);
        assert!(d.hung(a) && !d.hung(b));
        d.compose(&mut s).unwrap();
        assert_ne!(s.hash(), before);
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash(), "scale {scale}");
        // The application answers: the mark goes, and the frame is as before.
        assert_eq!(events(&mut d, a), [Event::Close]);
        assert!(!d.hung(a));
        d.compose(&mut s).unwrap();
        assert_eq!(s.hash(), before);
        assert_eq!(d.take_end(), None);
        // A late answer: the second request queues the owner, but the application reads its
        // `Close` before the kernel takes it, so nobody is ended.
        d.key(u32::from(b'w'), SUPER);
        d.set_time(1000 + 2 * HANG_MS);
        assert!(d.hung(a));
        d.key(u32::from(b'w'), SUPER);
        assert_eq!(events(&mut d, a), [Event::Close]);
        assert_eq!(d.take_end(), None);
        // It does not answer again: a second request by key, then by the button, ends it.
        d.key(u32::from(b'w'), SUPER);
        d.set_time(1000 + 3 * HANG_MS);
        assert!(d.hung(a));
        d.key(u32::from(b'w'), SUPER);
        let (x, y, _, _) = d.window(a).unwrap().close_box().unwrap();
        d.pointer(-1000, -1000, 0);
        d.pointer(x + 2, y + 2, 1);
        d.pointer(0, 0, 0);
        assert_eq!((d.take_end(), d.take_end()), (Some(1), None));
        assert_eq!(events(&mut d, a), [Event::Close]); // the first request only
        assert!(d.window(a).is_some()); // the desk closes nothing itself
        // The kernel ends the owner, which closes its window.
        d.close(a);
        assert_eq!(d.take_end(), None);
    }
    let mut buf = [0u8; LABEL];
    assert_eq!(with_hung(b"Term", true, &mut buf), b"Term (not responding)");
    let long = [b'x'; TITLE_MAX];
    assert_eq!(with_hung(&long, true, &mut buf).len(), LABEL);
    assert_eq!(with_hung(b"Term", false, &mut buf), b"Term");
}

/// The close button turns red under the pointer, and composition by damage still equals a
/// full one as the pointer enters and leaves it.
#[test]
fn close_button_hover() {
    for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut d = Desk::new(w, h, scale);
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        let a = d.create(1, 100, 50).unwrap();
        put(&mut d, a, 16, 16);
        d.compose(&mut s).unwrap();
        let (x, y, side, _) = d.window(a).unwrap().close_box().unwrap();
        let k = scale as i64;
        let corner = |s: &Surface| s.get((x * k) as usize, (y * k) as usize);
        assert_eq!(corner(&s), BAR_ON);
        d.pointer(-1000, -1000, 0);
        d.pointer(x + side - 1, y + 1, 0);
        d.compose(&mut s).unwrap();
        assert_eq!(corner(&s), CLOSE_HOT);
        d.pointer(1, 0, 0); // just right of the button
        d.compose(&mut s).unwrap();
        assert_eq!(corner(&s), BAR_ON);
        // Not red while a press held in b's content passes over it, red at the release.
        let b = d.create(2, 100, 50).unwrap();
        put(&mut d, b, 200, 200);
        let at = d.ptr;
        d.pointer(200 + 10 - at.0, 200 + TITLE + 10 - at.1, 1);
        let at = d.ptr;
        d.pointer(x + 2 - at.0, y + 2 - at.1, 1);
        d.compose(&mut s).unwrap();
        assert_eq!(corner(&s), IDLE_BAR);
        d.pointer(0, 0, 0);
        d.compose(&mut s).unwrap();
        assert_eq!(corner(&s), CLOSE_HOT);
        d.pointer(-3, 0, 0);
        d.compose(&mut s).unwrap();
        // The maximise and minimise buttons turn lighter, one at a time (#432).
        let (mx, nx) = {
            let win = d.window(a).unwrap();
            (win.max_box().unwrap().0, win.min_box().unwrap().0)
        };
        let at = d.ptr;
        d.pointer(mx + 1 - at.0, y + 1 - at.1, 0);
        d.compose(&mut s).unwrap();
        let lit = |s: &Surface, bx: i64| s.get((bx * k) as usize, (y * k) as usize);
        assert_eq!(
            (lit(&s, mx), lit(&s, nx), corner(&s)),
            (BUTTON_HOT, IDLE_BAR, IDLE_BAR)
        );
        d.pointer(nx - mx, 0, 0);
        d.compose(&mut s).unwrap();
        assert_eq!((lit(&s, mx), lit(&s, nx)), (IDLE_BAR, BUTTON_HOT));
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash(), "scale {scale}");
    }
}

#[test]
fn snap_silent_hold_before_title_drag() {
    let usb = Some((2, 3));
    for (owner, other, detach) in [
        (None, usb, false),
        (usb, None, false),
        (usb, None, true),
        (usb, Some((3, 3)), true),
    ] {
        let (mut d, s) = one_window();
        to_at(&mut d, (40, 110));
        d.mouse_report_from(other, 0, 0, 1, 0); // held on wallpaper
        d.mouse_report_from(owner, 90, 0, 0, 0);
        d.mouse_report_from(owner, 0, 0, 1, 0);
        d.mouse_report_from(owner, 20, 0, 1, 0);
        assert_eq!(geometry(&d, s), (120, 100, 100, 50));
        if detach {
            d.usb_mouse_detach(owner.unwrap());
        } else {
            d.mouse_report_from(owner, 0, 0, 0, 0);
        }
        // No report from the wallpaper mouse since before the title press.
        d.mouse_report_from(other, 1, 0, 1, 0);
        assert!(d.grab.is_none(), "{owner:?} {other:?} {detach}");
        d.mouse_report_from(other, -151, 0, 1, 0);
        assert_eq!(d.snap_preview(), None);
        d.mouse_report_from(other, 0, 0, 0, 0);
        assert_eq!(geometry(&d, s), (120, 100, 100, 50));
        d.mouse_report_from(other, 150, 0, 1, 0);
        d.mouse_report_from(other, -150, 0, 1, 0);
        d.mouse_report_from(other, 0, 0, 0, 0);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
    }
}

#[test]
fn snap_masked_motion_preserves_content_release() {
    let usb = Some((2, 3));
    for (owner, other, detach) in [
        (None, usb, false),
        (usb, None, false),
        (usb, None, true),
        (usb, Some((3, 3)), true),
    ] {
        let (mut d, s) = one_window();
        to_at(&mut d, (130, 110));
        d.mouse_report_from(owner, 0, 0, 1, 0);
        d.mouse_report_from(other, 0, 0, 1, 0);
        d.mouse_report_from(owner, 10, 0, 0, 0);
        d.mouse_report_from(owner, 0, 30, 1, 0);
        assert!(matches!(d.grab, Some(Grab::Content(_))));
        events(&mut d, s);
        d.mouse_report_from(other, 5, 0, 1, 0);
        assert_eq!(d.owned_buttons, 1, "{owner:?} {other:?} {detach}");
        assert_eq!(
            events(&mut d, s),
            [Event::Pointer {
                x: 32,
                y: 16,
                buttons: 1
            }]
        );
        if detach {
            d.usb_mouse_detach(owner.unwrap());
        } else {
            d.mouse_report_from(owner, 0, 0, 0, 0);
        }
        assert_eq!(
            events(&mut d, s),
            [Event::Pointer {
                x: 32,
                y: 16,
                buttons: 0
            }]
        );
        assert!(d.grab.is_none());
    }
}

#[test]
fn snap_content_chord_keeps_each_sources_buttons() {
    let (mut d, s) = one_window();
    let usb = (2, 3);
    to_at(&mut d, (130, 110));
    d.mouse_report(0, 0, 1, 0);
    d.mouse_report_from(Some(usb), 0, 0, 1, 0);
    d.mouse_report(10, 0, 0, 0);
    d.mouse_report(0, 30, 1, 0);
    events(&mut d, s);
    // USB left is still masked. Its fresh right joins the PS/2 content press.
    d.mouse_report_from(Some(usb), 0, 0, 3, 0);
    d.mouse_report_from(Some(usb), 0, 0, 2, 0);
    d.mouse_report(0, 0, 0, 0);
    assert_eq!(d.owned_buttons, 2);
    d.usb_mouse_detach(usb);
    assert_eq!(d.owned_buttons, 0);
    assert!(d.mice.is_empty());
    assert!(matches!(
        events(&mut d, s).as_slice(),
        [
            Event::Pointer { buttons: 3, .. },
            Event::Pointer { buttons: 3, .. },
            Event::Pointer { buttons: 2, .. },
            Event::Pointer { buttons: 0, .. },
        ]
    ));
    d.mouse_report_from(Some((3, 3)), 0, 0, 1, 0);
    assert_eq!(d.owned_buttons, 1);
}

#[test]
fn snap_foreign_hold_needs_its_own_release() {
    let usb = Some((2, 3));
    let second = Some((3, 3));
    for (owner, other, detach) in [
        (None, usb, false),
        (usb, None, false),
        (usb, None, true),
        (usb, second, false),
        (usb, second, true),
    ] {
        let (mut d, s) = one_window();
        to_at(&mut d, (130, 110));
        d.mouse_report_from(owner, 0, 0, 1, 0);
        d.mouse_report_from(owner, 20, 0, 1, 0);
        d.mouse_report_from(other, 0, 0, 1, 0);
        if detach {
            d.usb_mouse_detach(owner.unwrap());
        } else {
            d.mouse_report_from(owner, 0, 0, 0, 0);
        }
        // Still held over the title, then moved to the edge and released.
        d.mouse_report_from(other, 1, 0, 1, 0);
        assert!(d.grab.is_none(), "{owner:?} {other:?} {detach}");
        d.mouse_report_from(other, -1000, 0, 1, 0);
        assert_eq!(d.snap_preview(), None);
        d.mouse_report_from(other, 0, 0, 0, 0);
        assert_eq!(geometry(&d, s), (120, 100, 100, 50));
        to_at(&mut d, (150, 110));
        d.mouse_report_from(other, 0, 0, 1, 0);
        d.mouse_report_from(other, -150, 0, 1, 0);
        assert_eq!(d.snap_preview(), Some(d.side(false)));
        d.mouse_report_from(other, 0, 0, 0, 0);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
    }
}

#[test]
fn snap_suppresses_only_buttons_seen_during_drag() {
    let (mut d, s) = one_window();
    let other = Some((2, 3));
    to_at(&mut d, (130, 110));
    d.mouse_report(0, 0, 1, 0);
    d.mouse_report(-130, 0, 1, 0);
    d.mouse_report_from(other, 0, 0, 3, 0);
    d.mouse_report(0, 0, 0, 0);
    assert_eq!(geometry(&d, s), (0, 0, 314, 425));
    d.mouse_report_from(other, 120, -100, 3, 0);
    assert!(d.grab.is_none());
    // Releasing left alone makes a new left drag eligible while right stays masked.
    d.mouse_report_from(other, 0, 0, 2, 0);
    d.mouse_report_from(other, 0, 0, 3, 0);
    assert_eq!(d.buttons, 1);
    d.mouse_report_from(other, 520, 100, 3, 0);
    assert_eq!(d.snap_preview(), Some(d.side(true)));
    d.mouse_report_from(other, 0, 0, 2, 0);
    assert_eq!(geometry(&d, s), (320, 0, 314, 425));
    d.mouse_report_from(other, 0, 0, 0, 0);
    assert!(d.mice.is_empty());
}

#[test]
fn snap_foreign_detach_and_replacement() {
    let (mut d, s) = one_window();
    to_at(&mut d, (130, 110));
    d.mouse_report(0, 0, 1, 0);
    d.mouse_report(20, 0, 1, 0);
    // Repeated replacements on one endpoint cannot exhaust suppression slots.
    for generation in 2..66 {
        d.mouse_report_from(Some((generation, 3)), 0, 0, 1, 0);
        d.usb_mouse_detach((generation, 3));
        assert_eq!(d.mice.len(), 1); // Only the PS/2 owner remains.
    }
    let other = Some((66, 5));
    d.mouse_report_from(other, 0, 0, 1, 0);
    d.mouse_report_from(Some((66, 3)), 0, 0, 1, 0);
    d.usb_mouse_detach((66, 3));
    d.mouse_report(0, 0, 0, 0);
    d.mouse_report_from(other, 0, 0, 1, 0);
    assert!(d.grab.is_none());
    let replacement = Some((67, 3));
    d.mouse_report_from(replacement, 0, 0, 1, 0);
    d.mouse_report_from(other, 0, 0, 0, 0);
    d.mouse_report_from(replacement, -150, 0, 1, 0);
    d.mouse_report_from(replacement, 0, 0, 0, 0);
    assert_eq!(geometry(&d, s), (0, 0, 314, 425));
}

#[test]
fn snap_only_drag_owner_can_release() {
    let usb = Some((2, 3));
    for (owner, other) in [
        (None, usb),
        (usb, None),
        (usb, Some((3, 3))),
        (usb, Some((2, 5))),
    ] {
        let (mut d, s) = one_window();
        to_at(&mut d, (130, 110));
        d.mouse_report_from(owner, 0, 0, 1, 0);
        d.mouse_report_from(owner, -130, 0, 1, 0);
        d.mouse_report_from(other, 0, 0, 0, 0);
        assert_eq!(geometry(&d, s), (-30, 100, 100, 50));
        assert_eq!(d.snap_preview(), Some(d.side(false)));
        if let Some(source) = other {
            d.mouse_report_from(other, 50, 20, 1, 0);
            d.usb_mouse_detach(source);
            assert_eq!(d.snap_preview(), Some(d.side(false)));
        }
        d.mouse_report_from(owner, 0, 0, 0, 0);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
        assert_eq!(d.snap_preview(), None);
    }
}

#[test]
fn snap_mouse_disconnect() {
    let (mut d, s) = one_window();
    to_at(&mut d, (130, 110));
    let first = (2, 3);
    let replacement = (3, 3);
    d.mouse_report_from(Some(first), 0, 0, 1, 0);
    d.mouse_report_from(Some(first), -130, 0, 1, 0);
    assert_eq!(d.snap_preview(), Some(d.side(false)));
    d.usb_mouse_detach(first);
    assert_eq!(d.snap_preview(), None);
    assert_eq!(geometry(&d, s), (-30, 100, 100, 50));
    d.mouse_report_from(Some(replacement), 8, 0, 0, 0);
    assert_eq!(geometry(&d, s), (-30, 100, 100, 50));
    d.mouse_report_from(Some(replacement), 0, 0, 1, 0);
    d.mouse_report_from(Some(replacement), -8, 0, 1, 0);
    assert_eq!(d.snap_preview(), Some(d.side(false)));
    d.usb_mouse_detach(first);
    assert_eq!(d.snap_preview(), Some(d.side(false)));
    d.usb_mouse_detach(replacement);
    to_at(&mut d, (20, 140));
    events(&mut d, s);
    d.mouse_report_from(Some(replacement), 0, 0, 1, 0);
    d.usb_mouse_detach(replacement);
    assert!(matches!(
        events(&mut d, s).as_slice(),
        [
            Event::Pointer { buttons: 1, .. },
            Event::Pointer { buttons: 0, .. }
        ]
    ));
}

#[test]
fn snap_return_to_press_edge() {
    let (mut d, s) = one_window();
    put(&mut d, s, -30, 100);
    to_at(&mut d, (0, 110));
    d.pointer(0, 0, 1);
    assert_eq!(d.snap_preview(), None);
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, s), (-30, 100, 100, 50));
    d.set_time(DOUBLE_MS + 1);
    d.pointer(0, 0, 1);
    d.pointer(50, 0, 1);
    d.pointer(-50, 0, 1);
    assert_eq!(d.snap_preview(), Some(d.side(false)));
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, s), (0, 0, 314, 425));
}

#[test]
fn snap_resize_owns_geometry() {
    let (mut d, s) = one_window();
    d.key(K_LEFT, SUPER);
    to_at(&mut d, (319, 100));
    d.pointer(0, 0, 1);
    d.key(K_UP, SUPER);
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, s), (0, 0, 314, 425));
    assert!(!d.window(s).unwrap().maximised());
    d.key(K_UP, SUPER);
    assert_eq!(geometry(&d, s), (0, 0, 634, 425));
    assert!(d.window(s).unwrap().maximised());
}

#[test]
fn snap_retile_preserves_floating_origin() {
    let (mut d, s) = one_window();
    d.key(K_RIGHT, SUPER);
    to_at(&mut d, (480, 10));
    d.pointer(0, 0, 1);
    d.pointer(-160, -10, 1);
    d.pointer(0, 0, 0);
    assert!(d.window(s).unwrap().maximised());
    d.key(K_UP, SUPER);
    assert_eq!(geometry(&d, s), (100, 100, 100, 50));
}

#[test]
fn snap_edges_and_corners() {
    for scale in [1, 2] {
        for (edge, frame) in [
            ((0, 1), (0, 0, 320, 453)),
            ((640, 451), (320, 0, 321, 453)),
            ((0, 0), (0, 0, 320, 226)),
            ((640, 0), (320, 0, 321, 226)),
            ((0, 452), (0, 226, 320, 227)),
            ((640, 480), (320, 226, 321, 227)),
            ((1, 0), (0, 0, 641, 453)),
        ] {
            let mut d = Desk::new(641 * scale, 481 * scale, scale);
            let s = d.create(1, 100, 50).unwrap();
            put(&mut d, s, 100, 100);
            to_at(&mut d, (130, 110));
            d.pointer(0, 0, 1);
            events(&mut d, s);
            to_at(&mut d, edge);
            assert_eq!(d.snap_preview(), Some(frame));
            assert_eq!(d.window(s).unwrap().outer().2, 106);
            assert!(events(&mut d, s).is_empty());
            d.pointer(0, 0, 0);
            let win = d.window(s).unwrap();
            assert_eq!(win.outer(), frame);
            assert_eq!(win.maximised(), frame.2 == 641);
            assert_eq!(d.snap_preview(), None);
            assert_eq!(
                events(&mut d, s),
                [Event::Resize {
                    w: (frame.2 - 6) as u32,
                    h: (frame.3 - 27) as u32,
                }]
            );
            to_at(&mut d, (frame.0 + 30, frame.1 + 10));
            d.pointer(0, 0, 1);
            assert_eq!(d.window(s).unwrap().outer(), frame);
            to_at(&mut d, (220, 170));
            d.pointer(0, 0, 0);
            assert_eq!(geometry(&d, s), (220 - 30 * 106 / frame.2, 160, 100, 50));
        }
    }
}

#[test]
fn snap_keys_and_refusals() {
    let (mut d, s) = one_window();
    to_at(&mut d, (130, 110));
    d.pointer(0, 0, 1);
    d.pointer(100, -110, 0);
    assert!(d.window(s).unwrap().maximised());
    d.key(K_UP, SUPER);
    assert_eq!(geometry(&d, s), (100, 100, 100, 50));
    events(&mut d, s);
    d.key(K_LEFT, SUPER);
    assert_eq!(geometry(&d, s), (0, 0, 314, 425));
    d.key(K_RIGHT, SUPER);
    d.key(K_RIGHT, SUPER);
    assert_eq!(geometry(&d, s), (320, 0, 314, 425));
    assert_eq!(events(&mut d, s), [Event::Resize { w: 314, h: 425 }]);
    d.set_min(s, 400, 300).unwrap();
    d.key(K_UP, SUPER);
    d.key(K_LEFT, SUPER);
    assert_eq!(geometry(&d, s), (0, 0, 634, 425));
    d.key(K_UP, SUPER);
    assert_eq!(geometry(&d, s), (100, 100, 100, 50));
    let mut d = Desk::new(2048, 2048, 1);
    let big = d.create(1, 2048, 1500).unwrap();
    let s = d.create(2, 100, 50).unwrap();
    let start = geometry(&d, s);
    events(&mut d, s);
    d.key(K_RIGHT, SUPER);
    assert_eq!(geometry(&d, s), start);
    assert!(events(&mut d, s).is_empty());
    d.close(big);
    d.key(K_RIGHT, SUPER);
    assert_eq!(geometry(&d, s), (1024, 0, 1018, 1993));
}

#[test]
fn snap_restore_retries_after_pixel_pressure() {
    let mut d = desk();
    let s = d.create(1, 1600, 1400).unwrap();
    d.key(K_LEFT, SUPER);
    let big = d.create(2, 1600, 1400).unwrap();
    // The second window covers the desk below y=8.
    to_at(&mut d, (80, 6));
    d.pointer(0, 0, 1);
    events(&mut d, s);
    d.pointer(30, 60, 1);
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, s), (0, 0, 314, 425));
    assert!(events(&mut d, s).is_empty());
    d.close(big);
    to_at(&mut d, (80, 10));
    d.pointer(0, 0, 1);
    d.pointer(30, 60, 0);
    assert_eq!(geometry(&d, s), (-291, 60, 1600, 1400));
}

#[test]
fn snap_preview_damage_and_cancellation() {
    let (mut d, s) = one_window();
    let mut px = vec![0; 640 * 480];
    let mut surface = Surface::new(640, 480, 640, true, &mut px).unwrap();
    for close in [false, true] {
        to_at(&mut d, (130, 110));
        d.pointer(0, 0, 1);
        to_at(&mut d, (0, 150));
        d.compose(&mut surface).unwrap();
        assert_eq!(surface.get(319, 350), ui::pal().focus);
        d.key(K_RIGHT, SUPER);
        assert_eq!(d.snap_preview(), Some((0, 0, 320, 452)));
        if close {
            d.close(s);
        } else {
            d.pointer(130, -40, 0);
            assert_eq!(geometry(&d, s), (100, 100, 100, 50));
        }
        d.compose(&mut surface).unwrap();
        let partial = surface.hash();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut surface).unwrap();
        assert_eq!(partial, surface.hash());
    }
}

/// Super+Up, the maximise button and a double click on the title bar fill the area above
/// the panel and restore the geometry kept (GUI5); each change queues `Resize`.
#[test]
fn maximise_and_restore() {
    let full = |d: &Desk| (d.w - 2 * BORDER, d.h - PANEL - TITLE - BORDER);
    let geo = |d: &Desk, s: usize| {
        let w = d.window(s).unwrap();
        (w.x, w.y, w.w as i64, w.h as i64, w.maximised())
    };
    let mut d = desk();
    let a = d.create(1, 200, 100).unwrap();
    put(&mut d, a, 30, 40);
    events(&mut d, a);
    let (fw, fh) = full(&d);
    assert_eq!((fw, fh), (634, 425));
    // Super+Up, twice.
    d.key(K_UP, SUPER);
    assert_eq!(geo(&d, a), (0, 0, fw, fh, true));
    assert_eq!(
        events(&mut d, a),
        [Event::Resize {
            w: fw as u32,
            h: fh as u32
        }]
    );
    d.key(K_UP, SUPER);
    assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
    assert_eq!(events(&mut d, a), [Event::Resize { w: 200, h: 100 }]);
    // Super+Shift+Up is no global key: it reaches the window.
    d.key(K_UP, SUPER | SHIFT);
    assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
    events(&mut d, a);
    // The button, at the press; the press grabs nothing.
    let (x, y, _, _) = d.window(a).unwrap().max_box().unwrap();
    d.pointer(-1000, -1000, 0);
    d.pointer(x + 2, y + 2, 1);
    d.pointer(40, 40, 1);
    d.pointer(0, 0, 0);
    assert_eq!(geo(&d, a), (0, 0, fw, fh, true));
    let (x, y, _, _) = d.window(a).unwrap().max_box().unwrap();
    assert_eq!(x, 640 - BORDER - 3 - 2 * CLOSE);
    d.pointer(-1000, -1000, 0);
    d.pointer(x + 2, y + 2, 1);
    d.pointer(0, 0, 0);
    assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
    // A double click on the title bar within DOUBLE_MS and DOUBLE_PX.
    let click = |d: &mut Desk, ms: u64, dx: i64| {
        d.set_time(ms);
        d.pointer(dx, 0, 1);
        d.pointer(0, 0, 0);
    };
    d.pointer(-1000, -1000, 0);
    d.pointer(60, 50, 0);
    click(&mut d, 1000, 0);
    click(&mut d, 1000 + DOUBLE_MS, DOUBLE_PX);
    assert_eq!(geo(&d, a), (0, 0, fw, fh, true));
    d.pointer(-1000, -1000, 0);
    d.pointer(60, 10, 0);
    click(&mut d, 2000, 0);
    click(&mut d, 2001, 0);
    assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
    // Too slow, too far, or in the content: no double click.
    d.pointer(-1000, -1000, 0);
    d.pointer(60, 50, 0);
    click(&mut d, 5000, 0);
    click(&mut d, 5001 + DOUBLE_MS, 0);
    click(&mut d, 5002 + DOUBLE_MS, DOUBLE_PX + 1);
    let at = d.ptr;
    d.pointer(0, 80 - at.1, 0);
    click(&mut d, 5003 + DOUBLE_MS, 0);
    click(&mut d, 5004 + DOUBLE_MS, 0);
    assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
    // A maximised window that is moved and resized still restores what was kept.
    d.key(K_UP, SUPER);
    d.key(K_RIGHT, ALT);
    d.key(K_LEFT, ALT | SHIFT);
    assert_eq!(geo(&d, a), (STEP, 0, fw - STEP, fh, true));
    d.key(K_UP, SUPER);
    assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
    // While the launcher has the focus, Super+Up does nothing.
    d.key(u32::from(b' '), SUPER);
    d.key(K_UP, SUPER);
    assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
    d.key(0x1B, 0);
    // A frame under four buttons wide has no maximise button.
    let n = d.create(1, 60, 20).unwrap();
    assert!(d.window(n).unwrap().close_box().is_some());
    assert_eq!(d.window(n).unwrap().max_box(), None);
    // A window under the minimum size comes back at its own size (#432).
    let t = d.create(1, MIN_W - 6, MIN_H - 4).unwrap();
    d.key(K_UP, SUPER);
    assert!(geo(&d, t).4);
    d.key(K_UP, SUPER);
    let size = (MIN_W as i64 - 6, MIN_H as i64 - 4);
    assert_eq!(
        (geo(&d, t).2, geo(&d, t).3, geo(&d, t).4),
        (size.0, size.1, false)
    );
    // A maximise past the pixel bound changes nothing.
    let mut d = Desk::new(4000, 2200, 1);
    let big = d.create(1, 2048, 2000).unwrap();
    let s = d.create(2, 100, 100).unwrap();
    let was = geo(&d, s);
    events(&mut d, s);
    d.key(K_UP, SUPER);
    assert_eq!(geo(&d, s), was);
    assert!(events(&mut d, s).is_empty());
    d.close(big);
    d.key(K_UP, SUPER);
    assert!(geo(&d, s).4);
}

/// The maximise chevron and restore diamond, drawn by damage as a full composition draws them,
/// at scales 1 and 2.
#[test]
fn maximise_composition() {
    for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut d = Desk::new(w, h, scale);
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        let a = d.create(1, 100, 50).unwrap();
        let b = d.create(2, 100, 50).unwrap();
        put(&mut d, a, 16, 16);
        put(&mut d, b, 300, 200);
        d.compose(&mut s).unwrap();
        let (x, y, side, _) = d.window(b).unwrap().max_box().unwrap();
        let k = scale as i64;
        // The up chevron has ink at its peak, none below the centre.
        let mark = |s: &Surface, x: i64, y: i64, row: i64| {
            s.get(((x + side / 2) * k) as usize, ((y + row) * k) as usize)
        };
        assert_ne!(mark(&s, x, y, 6), BAR_ON);
        assert_eq!(mark(&s, x, y, 13), BAR_ON);
        d.key(K_UP, SUPER);
        d.compose(&mut s).unwrap();
        let (x, y, _, _) = d.window(b).unwrap().max_box().unwrap();
        // The diamond has a lower vertex and an empty centre.
        assert_eq!(mark(&s, x, y, 6), BAR_ON);
        assert_ne!(mark(&s, x, y, 13), BAR_ON);
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash());
        d.key(K_UP, SUPER);
        d.compose(&mut s).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash());
    }
}

#[test]
fn switcher_tracks_focus_and_commits_on_last_alt_release() {
    let mut d = desk();
    let a = d.create(1, 40, 20).unwrap();
    let b = d.create(2, 40, 20).unwrap();
    let c = d.create(3, 40, 20).unwrap();
    d.set_focus(Some(a));
    d.key(K_DOWN, SUPER);
    assert_eq!(d.focus(), Some(c));
    for slot in [a, b, c] {
        events(&mut d, slot);
    }
    for scan in [0x38, 0xE0, 0x38, 0x0F, 0x8F] {
        d.scan(scan);
    }
    assert_eq!(d.switching, Some(a));
    d.scan(0x0F);
    assert_eq!(d.switching, Some(b));
    d.scan(0x0F);
    assert_eq!(d.switching, Some(c));
    for scan in [0x2A, 0x0F, 0xAA, 0x0F, 0x0F, 0xB8, 0x1E, 0x3E] {
        d.scan(scan);
    }
    assert_eq!((d.switching, d.focus()), (Some(a), Some(c)));
    assert!(d.window(a).unwrap().minimised());
    for slot in [a, b, c] {
        assert!(events(&mut d, slot).is_empty());
    }
    d.scan(0xE0);
    d.scan(0xB8);
    assert_eq!((d.switching, d.focus()), (None, Some(a)));
    assert!(!d.window(a).unwrap().minimised());
    assert_eq!(events(&mut d, c), [Event::Focus(false)]);
    assert_eq!(events(&mut d, a), [Event::Focus(true)]);
    switch(&mut d, ALT);
    assert_eq!(d.focus(), Some(c));
}

#[test]
fn switcher_redraws_over_the_launcher() {
    for k in [1, 2] {
        let (w, h) = (640 * k, 480 * k);
        let mut d = Desk::new(w, h, k);
        let a = d.create(1, 80, 40).unwrap();
        let b = d.create(2, 80, 40).unwrap();
        d.key(0x20, ALT);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        d.compose(&mut s).unwrap();
        let before = s.hash();
        d.key(9, ALT);
        d.compose(&mut s).unwrap();
        let (x, y, _, _) = d.popup().unwrap();
        let selected = |s: &Surface, row| {
            s.get(
                (x as usize + 8) * k,
                (y as usize + HEADER as usize + 8 + row * (LINE as usize + 4)) * k,
            )
        };
        assert_eq!(selected(&s, 1), ui::SEL);
        d.key(9, ALT);
        d.compose(&mut s).unwrap();
        assert_eq!(selected(&s, 0), ui::SEL);
        assert_ne!(selected(&s, 1), ui::SEL);
        d.key(0x1B, ALT);
        d.compose(&mut s).unwrap();
        assert_eq!(s.hash(), before);
        assert_eq!((d.focus(), d.chrome()), (None, Some(Chrome::Launcher)));
        assert_eq!(d.z, [a, b]);
    }
}

type Scan = fn(&mut Desk, u8);
const SOURCES: [(Scan, Scan); 2] = [(Desk::scan, Desk::usb_scan), (Desk::usb_scan, Desk::scan)];

use crate::hid::Typist;

/// The bytes that release what `k` holds.
fn breaks(k: &mut Typist) -> Vec<u8> {
    let mut out = Vec::new();
    k.release_all(&mut |b| out.push(b));
    out
}

fn report(d: &mut Desk, k: &mut Typist, mods: u8, key: u8) {
    k.report(&[mods, 0, key, 0, 0, 0, 0, 0], 0, &mut |b| d.usb_scan(b))
        .unwrap();
}

#[test]
fn usb_alt_handoff_keeps_preview_until_all_up() {
    for (from, to) in [(4, 64), (64, 4)] {
        let (mut d, a, b) = shell_desk();
        d.minimise(b);
        let mut k = Typist::new(0x2B);
        report(&mut d, &mut k, from, 43);
        assert_eq!(d.switching, Some(b));
        assert!(k.report(&[to, 0, 43], 0, &mut |_| panic!()).is_err());
        report(&mut d, &mut k, to, 43); // Tab stays down across the handoff
        assert_eq!((d.switching, d.focus()), (Some(b), Some(a)));
        assert!(d.window(b).unwrap().minimised());
        report(&mut d, &mut k, 0, 0);
        assert_eq!((d.switching, d.focus()), (None, Some(b)));
        assert!(!d.window(b).unwrap().minimised());
    }
}

#[test]
fn idle_usb_detach_cancels_preview_but_preserves_held_alt() {
    let (mut d, a, b) = shell_desk();
    d.minimise(b);
    let mut first = Typist::new(0x2B);
    let mut idle = Typist::new(0x2B);
    report(&mut d, &mut first, 4, 43);
    assert_eq!(d.switching, Some(b));
    d.usb_detach(0, &breaks(&mut idle));
    assert_eq!((d.switching, d.focus()), (None, Some(a)));
    assert!(d.window(b).unwrap().minimised());
    report(&mut d, &mut first, 4, 0);
    report(&mut d, &mut first, 4, 43); // no new Alt make
    assert_eq!(d.switching, Some(b));
    report(&mut d, &mut first, 0, 0);
    assert_eq!(d.focus(), Some(b));
}

#[test]
fn usb_detach_releases_only_the_departing_keyboards_holds() {
    let (mut d, a, b) = shell_desk();
    let mut first = Typist::new(0x2B);
    let mut second = Typist::new(0x2B);
    report(&mut d, &mut first, 2, 0); // left Shift
    d.usb_detach(0, &breaks(&mut second)); // idle
    report(&mut d, &mut first, 2, 4);
    report(&mut d, &mut first, 0, 0);
    report(&mut d, &mut first, 0, 4);
    assert_eq!(
        events(&mut d, b),
        [
            Event::Key {
                code: 65,
                mods: SHIFT
            },
            Event::Key { code: 97, mods: 0 },
        ]
    );
    d.minimise(b);
    for alt in [4, 64] {
        // both keyboards use the same left or right Alt
        report(&mut d, &mut first, alt, 0);
        d.usb_detach(0, &breaks(&mut second));
        report(&mut d, &mut second, alt, 43); // Tab
        report(&mut d, &mut second, alt, 43); // duplicate report
        assert_eq!(d.switching, Some(b));
        d.usb_detach(0, &breaks(&mut second));
        assert_eq!((d.switching, d.focus()), (None, Some(a)));
        assert!(d.window(b).unwrap().minimised());
        report(&mut d, &mut second, 0, 43); // first Alt survived the detach
        assert_eq!(d.switching, Some(b));
        report(&mut d, &mut second, alt, 0);
        report(&mut d, &mut first, 0, 0);
        assert_eq!((d.switching, d.focus()), (Some(b), Some(a)));
        report(&mut d, &mut second, 0, 0); // ordinary last release restores
        assert_eq!(d.focus(), Some(b));
        assert!(!d.window(b).unwrap().minimised());
        d.minimise(b);
    }
}

#[test]
fn mixed_keyboards_commit_only_on_last_alt() {
    for (first, last) in SOURCES {
        let (mut d, a, b) = shell_desk();
        d.minimise(b);
        first(&mut d, 0x38);
        last(&mut d, 0x38);
        first(&mut d, 0x0F);
        first(&mut d, 0xB8);
        assert_eq!((d.switching, d.focus()), (Some(b), Some(a)));
        assert!(d.window(b).unwrap().minimised());
        last(&mut d, 0xB8);
        assert_eq!((d.switching, d.focus()), (None, Some(b)));
        assert!(!d.window(b).unwrap().minimised());
    }
}

#[test]
fn mixed_keyboard_loss_cancels_without_clearing_the_other_source() {
    for (lost, kept) in SOURCES {
        let (mut d, a, b) = shell_desk();
        d.minimise(b);
        events(&mut d, a);
        kept(&mut d, 0x38);
        lost(&mut d, 0x38);
        lost(&mut d, 0x0F);
        assert_eq!(d.switching, Some(b));
        kept(&mut d, 0x2A);
        lost(&mut d, 0x1D);
        kept(&mut d, 0xE0);
        lost(&mut d, 0xFF);
        assert_eq!((d.switching, d.focus()), (None, Some(a)));
        assert!(d.window(b).unwrap().minimised());
        lost(&mut d, 0x1E);
        kept(&mut d, 0x5B); // left Super completes the other source's prefix
        lost(&mut d, 0x1E);
        kept(&mut d, 0xE0);
        kept(&mut d, 0xDB);
        kept(&mut d, 0xB8);
        kept(&mut d, 0xAA);
        lost(&mut d, 0x1E);
        assert_eq!(
            events(&mut d, a),
            [
                Event::Key {
                    code: u32::from(b'A'),
                    mods: ALT | SHIFT
                },
                Event::Key {
                    code: u32::from(b'A'),
                    mods: ALT | SHIFT | SUPER
                },
                Event::Key {
                    code: u32::from(b'a'),
                    mods: 0
                },
            ]
        );
        assert!(d.window(b).unwrap().minimised());
    }
}

#[test]
fn dismissal_report_preserves_content_grab_and_later_wheel() {
    let mut d = desk();
    let a = d.create(1, 100, 50).unwrap();
    put(&mut d, a, 300, 208);
    d.mouse_report(0, 0, 1, 0);
    events(&mut d, a);
    d.key(9, ALT);
    d.mouse_report(0, 0, 3, 1);
    assert_eq!(d.switching, None);
    assert!(events(&mut d, a).is_empty());
    d.mouse_report(1, 0, 3, 2);
    assert!(matches!(
        events(&mut d, a).as_slice(),
        [
            Event::Pointer { buttons: 1, .. },
            Event::Wheel { dz: 2, .. }
        ]
    ));
    d.mouse_report(0, 0, 2, 0);
    d.mouse_report(0, 0, 0, 0);
    assert!(matches!(
        events(&mut d, a).as_slice(),
        [Event::Pointer { buttons: 0, .. }]
    ));
    assert!(d.grab.is_none());

    // A held panel press suppresses clicks, not wheel reports over a window.
    d.mouse_report(-1000, 1000, 1, 0);
    events(&mut d, a);
    d.mouse_report(320, 240 - d.h + 1, 1, -1);
    assert!(matches!(
        events(&mut d, a).as_slice(),
        [Event::Wheel { dz: -1, .. }]
    ));
}

#[test]
fn keyboard_loss_after_queued_alt_tab() {
    use crate::kbd::{INPUT_RING, InputRing, Src};
    for mouse in [true, false] {
        let mut d = desk();
        let a = d.create(1, 40, 20).unwrap();
        let b = d.create(2, 40, 20).unwrap();
        events(&mut d, b);
        let mut ring = InputRing::new();
        for _ in 0..INPUT_RING - 3 {
            ring.push(false, 0x9E); // harmless key releases
        }
        for byte in [0x38, 0x0F, 0xE0] {
            ring.push(false, byte);
        }
        ring.push(mouse, 0xB8); // mouse loss or a lost Alt release
        for _ in 0..INPUT_RING {
            let (src, byte) = ring.pop().unwrap();
            assert_eq!(src, Src::Kbd);
            d.scan(byte);
        }
        assert_eq!(d.switching, Some(a));
        if mouse {
            assert_eq!(ring.pop(), None);
            d.scan(0xB8); // extended release leaves left Alt held
            assert_eq!(d.switching, Some(a));
            d.scan(0xB8);
            assert_eq!(d.focus(), Some(a));
        } else {
            ring.push(false, 0x1E);
            while let Some((Src::Kbd, byte)) = ring.pop() {
                d.scan(byte);
            }
            assert_eq!((d.switching, d.focus()), (None, Some(b)));
            assert_eq!(events(&mut d, b), [Event::Key { code: 97, mods: 0 }]);
        }
    }
}

#[test]
fn switcher_keeps_selection_on_short_screen() {
    let mut d = Desk::new(320, 200, 1);
    for owner in 1..=MAX_WINDOWS {
        d.create(owner as u32, 40, 20).unwrap();
    }
    let mut px = vec![0; 320 * 200];
    let mut s = Surface::new(320, 200, 320, true, &mut px).unwrap();
    for _ in 0..MAX_WINDOWS {
        d.key(9, ALT);
        d.compose(&mut s).unwrap();
        let (x, y, _, h) = d.popup().unwrap();
        assert!(y + h <= d.h - PANEL);
        assert!((y + HEADER..y + h).any(|row| s.get((x + 8) as usize, row as usize) == ui::SEL));
    }
}

#[test]
fn switcher_cancel_close_and_slot_reuse() {
    let mut d = desk();
    let a = d.create(1, 40, 20).unwrap();
    let b = d.create(2, 40, 20).unwrap();
    let c = d.create(3, 40, 20).unwrap();
    for cancel in [0x01, 0xFF] {
        for scan in [0x38, 0x0F, cancel, 0xB8] {
            d.scan(scan);
        }
        assert_eq!((d.switching, d.focus()), (None, Some(c)));
    }
    put(&mut d, c, 300, 208); // the pointer is in c's content, under the preview
    events(&mut d, c);
    d.scan(0x38);
    d.scan(0x0F);
    d.mouse_report(0, 0, 1, 1);
    d.pointer(0, 0, 0);
    d.scan(0xB8);
    assert_eq!((d.switching, d.focus()), (None, Some(c)));
    assert!(events(&mut d, c).is_empty());
    d.scan(0x38);
    d.scan(0x0F);
    d.close(a);
    assert_eq!(d.switching, Some(b));
    d.close(b);
    assert_eq!(d.switching, None);
    let new = d.create(4, 40, 20).unwrap();
    d.set_focus(Some(c));
    d.scan(0xB8);
    assert_eq!(d.focus(), Some(c));
    d.minimise(c);
    d.minimise(new);
    switch(&mut d, ALT);
    assert_eq!(d.focus(), Some(new));
}

/// Super+Down and the minimise button hide a window, which then takes no input and passes
/// the focus on; its task button, the keyboard's panel and a focus change bring it back
/// with its content and place (GUI6).
#[test]
fn minimise_and_restore() {
    let geo = |d: &Desk, s: usize| {
        let w = d.window(s).unwrap();
        (w.x, w.y, w.w, w.h, w.minimised(), w.px[5 * w.w + 7])
    };
    let mut d = desk();
    let a = d.create(1, 200, 100).unwrap();
    let b = d.create(2, 200, 100).unwrap();
    put(&mut d, a, 30, 40);
    put(&mut d, b, 300, 200);
    d.draw(a, (7, 5, 1, 1), &[0x12_3456]).unwrap();
    let shown = (30, 40, 200, 100, false, 0x12_3456);
    switch(&mut d, ALT); // a takes the focus
    events(&mut d, a);
    events(&mut d, b);
    // Super+Down: a hides and b takes the focus.
    d.key(K_DOWN, SUPER);
    assert_eq!(geo(&d, a), (30, 40, 200, 100, true, 0x12_3456));
    assert_eq!(d.focus(), Some(b));
    assert_eq!(events(&mut d, a), [Event::Focus(false)]);
    assert_eq!(events(&mut d, b), [Event::Focus(true)]);
    // No input: keys go to b; a press or motion where a was reaches neither window.
    d.key(u32::from(b'k'), 0);
    d.pointer(-1000, -1000, 0);
    d.pointer(30 + 10, 40 + 5, 0);
    d.pointer(0, 0, 1);
    d.pointer(20, 0, 1);
    d.pointer(0, 30, 0);
    d.pointer(0, 0, 1);
    d.pointer(0, 0, 0);
    assert!(events(&mut d, a).is_empty());
    assert_eq!(
        events(&mut d, b),
        [Event::Key {
            code: 0x6B,
            mods: 0
        }]
    );
    assert_eq!(
        (geo(&d, a), d.focus()),
        ((30, 40, 200, 100, true, 0x12_3456), Some(b))
    );
    // The task list keeps a. Cancelling the preview leaves it hidden.
    d.key(9, ALT);
    assert_eq!(d.switching, Some(a));
    d.key(0x1B, ALT);
    assert_eq!(d.tasks(), [(a, 1), (b, 2)]);
    assert_eq!((d.focus(), &d.z[..]), (Some(b), &[a, b][..]));
    // A click on a's task button restores it on top with the focus.
    d.pointer(-1000, -1000, 0);
    d.pointer(TASK_X + 10, d.h - PANEL / 2, 1);
    d.pointer(0, 0, 0);
    assert_eq!(
        (geo(&d, a), d.focus(), d.z.last()),
        (shown, Some(a), Some(&a))
    );
    assert_eq!(events(&mut d, a), [Event::Focus(true)]);
    // The button hides it at the press, which grabs nothing.
    let (x, y, _, _) = d.window(a).unwrap().min_box().unwrap();
    assert_eq!(d.window(a).unwrap().max_box().unwrap().0, x + CLOSE);
    d.pointer(-1000, -1000, 0);
    d.pointer(x + 2, y + 2, 1);
    d.pointer(40, 40, 1);
    d.pointer(0, 0, 0);
    assert_eq!((geo(&d, a).4, d.focus()), (true, Some(b)));
    assert_eq!(d.window(b).unwrap().x, 300);
    // The keyboard's panel restores it: Alt+P, Right, Enter.
    d.key(u32::from(b'p'), ALT);
    d.key(K_RIGHT, 0);
    d.key(u32::from(b'\n'), 0);
    assert_eq!((geo(&d, a), d.focus(), d.chrome()), (shown, Some(a), None));
    // A maximised window stays maximised through a minimise.
    d.key(K_UP, SUPER);
    d.key(K_DOWN, SUPER);
    assert!(d.window(a).unwrap().maximised() && geo(&d, a).4);
    d.key(u32::from(b'p'), ALT);
    d.key(K_RIGHT, 0);
    d.key(u32::from(b'\n'), 0);
    assert!(d.window(a).unwrap().maximised() && !geo(&d, a).4);
    d.key(K_UP, SUPER);
    assert_eq!(geo(&d, a), shown);
    // Both hidden: cancelling the preview leaves both hidden.
    d.key(K_DOWN, SUPER);
    d.key(K_DOWN, SUPER);
    events(&mut d, a);
    events(&mut d, b);
    assert_eq!(d.focus(), None);
    d.key(u32::from(b'k'), 0);
    d.key(9, ALT);
    d.key(0x1B, ALT);
    d.key(u32::from(b' '), SUPER);
    d.key(K_DOWN, SUPER);
    d.key(0x1B, 0);
    assert_eq!(d.focus(), None);
    assert!(events(&mut d, a).is_empty() && events(&mut d, b).is_empty());
    // Super+Down while the launcher has the focus does nothing.
    d.pointer(-1000, -1000, 0);
    d.pointer(TASK_X + TASK_W + 10, d.h - PANEL / 2, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.focus(), Some(b));
    d.key(u32::from(b' '), SUPER);
    d.key(K_DOWN, SUPER);
    d.key(0x1B, 0);
    assert_eq!((geo(&d, b).4, d.focus()), (false, Some(b)));
    // Closing a hidden window keeps the focus.
    d.close(a);
    assert_eq!(d.focus(), Some(b));
    // A frame under five buttons wide has a maximise button but no minimise button.
    let n = d.create(1, 70, 20).unwrap();
    assert!(d.window(n).unwrap().max_box().is_some());
    assert_eq!(d.window(n).unwrap().min_box(), None);
}

/// A press on the minimise button reaches no window that was beneath it, also while held
/// and at the release; the pointer reaches windows again after the release (GUI6).
#[test]
fn minimise_press_reaches_no_window_beneath() {
    let mut d = desk();
    let b = d.create(2, 200, 100).unwrap();
    let a = d.create(1, 200, 100).unwrap();
    put(&mut d, b, 30, 40);
    put(&mut d, a, 40, 50);
    events(&mut d, a);
    events(&mut d, b);
    let (x, y, _, _) = d.window(a).unwrap().min_box().unwrap();
    d.pointer(-1000, -1000, 0);
    d.pointer(x + 2, y + 13, 1); // over b's content, below a's title bar
    assert!(d.window(b).unwrap().local(d.ptr).1 >= 0);
    d.pointer(5, 5, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.focus(), Some(b));
    assert_eq!(events(&mut d, b), [Event::Focus(true)]);
    d.pointer(1, 0, 0);
    assert!(matches!(
        events(&mut d, b)[..],
        [Event::Pointer { buttons: 0, .. }]
    ));
}

/// A window closed after a press on its title bar leaves no half double click for the next
/// window in its slot (#432).
#[test]
fn double_click_not_carried_to_a_new_window() {
    let mut d = desk();
    let a = d.create(1, 200, 100).unwrap();
    put(&mut d, a, 30, 40);
    d.set_time(1000);
    d.pointer(-1000, -1000, 0);
    d.pointer(60, 50, 1);
    d.pointer(0, 0, 0);
    d.close(a);
    let n = d.create(1, 200, 100).unwrap();
    assert_eq!(n, a);
    put(&mut d, n, 30, 40);
    d.set_time(1001);
    d.pointer(0, 0, 1);
    d.pointer(0, 0, 0);
    assert!(!d.window(n).unwrap().maximised());
}

/// A minimised window is not composed and its task button is dim; composition by damage
/// equals a full one, and the minimise chevron is drawn, at scales 1 and 2.
#[test]
fn minimise_composition() {
    for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
        let k = scale as i64;
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut bare = vec![0; w * h];
        let mut e = Surface::new(w, h, w, true, &mut bare).unwrap();
        Desk::new(w, h, scale).compose(&mut e).unwrap();
        let mut d = Desk::new(w, h, scale);
        let a = d.create(1, 100, 50).unwrap();
        let b = d.create(2, 100, 50).unwrap();
        put(&mut d, a, 16, 16);
        put(&mut d, b, 300, 200);
        d.compose(&mut s).unwrap();
        let (x, y, side, _) = d.window(b).unwrap().min_box().unwrap();
        let mid = usize::try_from((x + side / 2) * k).unwrap();
        assert_eq!(s.get(mid, ((y + 6) * k) as usize), BAR_ON);
        assert_ne!(s.get(mid, ((y + 11) * k) as usize), BAR_ON);
        // The 8x8 font draws whole pixels of the text colour: FG while shown, DIM hidden.
        let task = |s: &Surface| {
            let mut c = alloc::collections::BTreeSet::new();
            for py in ((h as i64 / k - PANEL + 8) * k)..((h as i64 / k - 8) * k) {
                for px in ((TASK_X + 8) * k)..((TASK_X + TASK_W - 8) * k) {
                    c.insert(s.get(px as usize, py as usize));
                }
            }
            c
        };
        assert!(task(&s).contains(&ui::FG));
        switch(&mut d, ALT);
        d.key(K_DOWN, SUPER);
        d.compose(&mut s).unwrap();
        let seen = task(&s);
        assert!(seen.contains(&ui::DIM) && !seen.contains(&ui::FG));
        // Where a was, the desk shows through.
        for (px, py) in [(20, 20), (60, 40), (110, 70)] {
            let (px, py) = ((px * k) as usize, (py * k) as usize);
            assert_eq!(s.get(px, py), e.get(px, py));
        }
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash());
        // Restored by its task button, it is drawn again as a full composition draws it.
        d.pointer(-1000, -1000, 0);
        d.pointer(TASK_X + 10, d.h - PANEL / 2, 1);
        d.pointer(0, 0, 0);
        d.compose(&mut s).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash());
        assert_ne!(
            s.get((20 * k) as usize, (20 * k) as usize),
            e.get((20 * k) as usize, (20 * k) as usize)
        );
    }
}

#[test]
fn event_records() {
    let r = Event::Pointer {
        x: -1,
        y: 2,
        buttons: 1,
    }
    .record();
    assert_eq!(r, [2, 0, 0, 0, 255, 255, 255, 255, 2, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(Event::Focus(true).record()[..8], [3, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(
        Event::Close.record(),
        [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    let mut t = [0; 32];
    let n = title_text(&mut t, 12, 3);
    assert_eq!(&t[..n], b"win 12 proc 3");
    let n = title_text(&mut t, u32::MAX, u32::MAX);
    assert_eq!(&t[..n], b"win 4294967295 proc 4294967295");
}

/// Moves the pointer to `at`.
fn to_at(d: &mut Desk, at: (i64, i64)) {
    let p = d.ptr;
    d.pointer(at.0 - p.0, at.1 - p.1, d.buttons);
}

/// A desk with one 100 by 50 window, frame at 100,100 (106 by 77), its events read.
fn one_window() -> (Desk, usize) {
    let mut d = desk();
    let a = d.create(1, 100, 50).unwrap();
    put(&mut d, a, 100, 100);
    events(&mut d, a);
    (d, a)
}

fn geometry(d: &Desk, s: usize) -> (i64, i64, usize, usize) {
    let w = d.window(s).unwrap();
    (w.x, w.y, w.w, w.h)
}

#[test]
fn switcher_restores_modal_group() {
    let (mut d, p) = one_window();
    let c = d.create_child(1, p, WS_MODAL, [0, 0, 80, 40]).unwrap();
    let b = d.create(2, 40, 20).unwrap();
    let a = d.create(3, 40, 20).unwrap();
    assert_eq!(d.mru().collect::<Vec<_>>(), [a, b, p]);
    switch(&mut d, ALT | SHIFT);
    assert_eq!(d.focus(), Some(c));
    assert_eq!(d.z, [b, a, p, c]);
    assert_eq!(d.switch_rows(), 3);
    d.minimise(c);
    assert_eq!(d.focus(), Some(a));
    switch(&mut d, ALT);
    assert_eq!(d.focus(), Some(c));
    assert!(d.shown(p) && d.shown(c));
    events(&mut d, p);
    events(&mut d, c);
    d.key(65, 0);
    assert_eq!(events(&mut d, c), [Event::Key { code: 65, mods: 0 }]);
    assert!(!d.pending(p));
    switch(&mut d, ALT);
    assert_eq!(d.focus(), Some(a));
    d.scan(0x38);
    d.scan(0x0f);
    assert_eq!(d.switching, Some(p));
    d.close(c);
    d.scan(0xb8);
    assert_eq!(d.focus(), Some(p));
}

#[test]
fn menu_drag_keeps_opposite_edges_until_work_area_clamps() {
    let bottom = 480 - PANEL;
    let x = 640 - 192 - 2 * BORDER;
    let y = bottom - 62 - TITLE - BORDER;
    for (at, dx, dy, left, top) in [
        ((x + 50, bottom - 1), 0, -8, 0, 0),
        ((x + 50, y + 1), 0, 8, 0, 8),
        ((639, y + 40), -8, 0, 0, 0),
        ((x + 1, y + 40), 8, 0, 8, 0),
        ((639, bottom - 1), -8, -8, 0, 0),
        ((x + 1, bottom - 1), 8, -8, 8, 0),
        ((639, y + 1), -8, 8, 0, 8),
        ((x + 1, y + 1), 8, 8, 8, 8),
    ] {
        let (mut d, p) = one_window();
        let m = d.create_child(1, p, WS_MENU, [500, 300, 184, 54]).unwrap();
        d.key(K_DOWN, ALT | SHIFT);
        d.key(K_RIGHT, ALT | SHIFT);
        assert_eq!(geometry(&d, m), (x, y, 192, 62));
        to_at(&mut d, at);
        d.pointer(0, 0, 1);
        d.pointer(dx, dy, 1);
        let shrunk = (
            x + left,
            y + top,
            192 - dx.unsigned_abs() as usize,
            62 - dy.unsigned_abs() as usize,
        );
        assert_eq!(geometry(&d, m), shrunk, "{at:?}");
        d.pointer(-dx, -dy, 1);
        assert_eq!(geometry(&d, m), (x, y, 192, 62), "{at:?}");
        d.pointer(dx, dy, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, m), shrunk, "{at:?}");
    }
}

#[test]
fn menu_bottom_drag_clamps_then_returns_to_grab_frame() {
    for kind in [WS_MENU, WS_CHILD, WS_MODAL] {
        let (mut d, p) = one_window();
        let m = d.create_child(1, p, kind, [20, 20, 184, 54]).unwrap();
        let (x, y, _, _) = geometry(&d, m);
        to_at(&mut d, (x + 50, y + TITLE + 54 + BORDER - 1));
        d.pointer(0, 0, 1);
        d.pointer(0, 8, 1);
        assert_eq!(geometry(&d, m), (x, y, 184, 62));
        let extra = 480 - PANEL - (y + TITLE + 62 + BORDER) + 8;
        d.pointer(0, extra, 1);
        let shift = if kind == WS_MENU { 8 } else { 0 };
        assert_eq!(geometry(&d, m), (x, y - shift, 184, 62 + extra as usize));
        d.pointer(0, -extra, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, m), (x, y, 184, 62));
    }
}

#[test]
fn menu_resize_reclamps_without_changing_anchor() {
    let (mut d, p) = one_window();
    let x = 640 - 184 - 2 * BORDER;
    let y = 480 - PANEL - TITLE - 54 - BORDER;
    let rect = [(x - 100 - BORDER) as i32, (y - 100 - TITLE) as i32, 184, 54];
    for kind in [WS_CHILD, WS_MODAL, WS_MENU] {
        let m = d.create_child(1, p, kind, rect).unwrap();
        assert_eq!(geometry(&d, m), (x, y, 184, 54));
        d.damage = None;
        assert!(d.resize(m, 192, 62));
        let shift = if kind == WS_MENU { 8 } else { 0 };
        assert_eq!(geometry(&d, m), (x - shift, y - shift, 192, 62));
        let (left, top, right, bottom) = d.damage.take().unwrap();
        assert!(left <= x - shift && top <= y - shift && right >= 640 && bottom >= 480 - PANEL);
        assert!(d.set_size(m, 184, 54));
        assert_eq!(geometry(&d, m), (x, y, 184, 54));
        let (left, top, _, _) = d.damage.take().unwrap();
        assert!(left <= x - shift && top <= y - shift);
        d.close(m);
    }
}

#[test]
fn menu_press_survives_queued_motion_and_release() {
    use crate::ui::{Menu, MenuKind, Rect};
    let (mut d, p) = one_window();
    let mut menu = Menu::new(
        Rect::new(0, 0, 184, 32),
        MenuKind::Context,
        vec![
            b"Open".to_vec(),
            b"Copy path".to_vec(),
            b"Properties".to_vec(),
        ],
    );
    menu.open_key(32).unwrap();
    let m = d.create_child(1, p, WS_MENU, [0, 32, 184, 54]).unwrap();
    let (x, y, _, _) = geometry(&d, m);
    to_at(&mut d, (x + BORDER + 30, y + TITLE + 9));
    events(&mut d, m);
    d.pointer(0, 0, 1);
    d.pointer(0, 18, 1);
    d.pointer(0, 18, 1);
    d.pointer(0, 0, 0);
    let pointer = |y, buttons| Event::Pointer { x: 30, y, buttons };
    let queued = events(&mut d, m);
    assert_eq!(queued, [pointer(9, 1), pointer(45, 1), pointer(45, 0)]);
    let Event::Pointer { x, y, .. } = queued[0] else {
        unreachable!()
    };
    assert_eq!(menu.click(x.into(), y.into()), Some(0));
    assert!(d.grab.is_none());
}

#[test]
fn menu_rows_stay_above_panel_and_follow_parent_back() {
    let (mut d, p) = one_window();
    let rect = [50, 60, 184, 54];
    d.move_to(p, 616, 420);
    for kind in [WS_CHILD, WS_MODAL] {
        let child = d.create_child(1, p, kind, rect).unwrap();
        assert_eq!(geometry(&d, child), (616, 480 - PANEL - TITLE, 184, 54));
        d.close(child);
    }
    let m = d.create_child(1, p, WS_MENU, rect).unwrap();
    let x = 640 - 184 - 2 * BORDER;
    let y = 480 - PANEL - TITLE - 54 - BORDER;
    assert_eq!(geometry(&d, m), (x, y, 184, 54));
    assert_eq!(d.focus(), Some(m));
    to_at(&mut d, (x + BORDER + 30, y + TITLE + 48));
    d.pointer(0, 0, 1);
    assert!(matches!(
        events(&mut d, m).last(),
        Some(Event::Pointer {
            x: 30,
            y: 48,
            buttons: 1
        })
    ));
    d.pointer(0, 0, 0);
    d.move_to(p, 100, 100);
    assert_eq!(geometry(&d, m), (150 + BORDER, 160 + TITLE, 184, 54));
    d.move_to(m, -200, -200);
    assert_eq!(geometry(&d, m), (0, 0, 184, 54));
    d.close(m);
    let m = d
        .create_child(1, p, WS_MENU, [0, 0, 640, (480 - PANEL) as i32])
        .unwrap();
    assert_eq!(
        geometry(&d, m),
        (-BORDER, -TITLE, 640, (480 - PANEL) as usize)
    );
}

#[test]
fn child_offset_survives_clamping() {
    let (mut d, p) = one_window();
    let c = d.create_child(1, p, WS_CHILD, [50, 60, 80, 40]).unwrap();
    let start = geometry(&d, c);
    d.move_to(p, 616, 400);
    assert_eq!(geometry(&d, c), (616, 480 - PANEL - TITLE, 80, 40));
    to_at(&mut d, (630, 440));
    d.pointer(0, 0, 1);
    assert!(matches!(d.grab, Some(Grab::Move { slot, .. }) if slot == c));
    d.pointer(0, 0, 0);
    d.move_to(p, 100, 100);
    assert_eq!(geometry(&d, c), start);
    d.move_to(p, 616, 400);
    to_at(&mut d, (623, 440));
    d.pointer(0, 0, 1);
    d.pointer(0, -40, 1);
    d.pointer(0, 0, 0);
    d.move_to(p, 100, 100);
    assert_eq!(geometry(&d, c), (start.0, 88, 80, 40));
    to_at(&mut d, (start.0 + 14, 100));
    d.pointer(0, 0, 1);
    d.pointer(60 - start.0, -18, 1);
    d.pointer(0, 0, 0);
    d.move_to(p, 0, 0);
    d.move_to(p, 100, 100);
    assert_eq!(geometry(&d, c), (60, 70, 80, 40));
}

#[test]
fn child_grab_preserves_keyboard_parent_move() {
    for dy in [0, 12] {
        let (mut d, p) = one_window();
        let c = d.create_child(1, p, WS_CHILD, [50, 60, 80, 40]).unwrap();
        let (x, y, w, h) = geometry(&d, c);
        to_at(&mut d, (x + 14, y + 12));
        d.pointer(0, 0, 1);
        d.create(2, 100, 50).unwrap();
        switch(&mut d, ALT);
        assert_eq!(d.focus(), Some(p));
        assert!(matches!(d.grab, Some(Grab::Move { slot, .. }) if slot == c));
        d.key(K_RIGHT, ALT);
        assert_eq!(geometry(&d, c), (x + STEP, y, w, h));
        d.pointer(0, dy, 0);
        assert_eq!(geometry(&d, c), (x + STEP, y + dy, w, h));
        d.key(K_LEFT, ALT);
        assert_eq!(geometry(&d, c), (x, y + dy, w, h));
    }
}

#[test]
fn background_child_keeps_focus_and_order() {
    let (mut d, p) = one_window();
    let a = d.create(2, 60, 40).unwrap();
    let b = d.create(3, 80, 60).unwrap();
    events(&mut d, p);
    events(&mut d, b);
    let c = d.create_child(1, p, WS_CHILD, [10, 10, 60, 30]).unwrap();
    assert_eq!(d.z, [p, c, a, b]);
    assert_eq!(d.mru().collect::<Vec<_>>(), [b, a, p]);
    assert_eq!(d.focus(), Some(b));
    d.key(65, 0);
    assert_eq!(events(&mut d, b), [Event::Key { code: 65, mods: 0 }]);
    assert!(!d.pending(p) && !d.pending(c));
    d.close(c);
    let dialog = d.create_child(1, p, WS_MODAL, [10, 10, 60, 30]).unwrap();
    assert_eq!(d.z, [a, b, p, dialog]);
    assert_eq!(d.focus(), Some(dialog));
}

#[test]
fn outside_chord_dismisses_grabbed_menu() {
    let (mut d, p) = one_window();
    let menu = d.create_child(1, p, WS_MENU, [60, 10, 120, 60]).unwrap();
    to_at(&mut d, (175, 165));
    d.pointer(0, 0, 1);
    assert!(d.grab == Some(Grab::Content(menu)));
    to_at(&mut d, (110, 130));
    d.pointer(0, 0, 3);
    assert!(d.window(menu).is_none() && d.grab.is_none());
    assert_eq!(d.focus(), Some(p));
    d.pointer(0, 0, 2);
    d.pointer(0, 0, 0);
    assert_eq!(events(&mut d, p), [Event::Focus(false), Event::Focus(true)]);
    d.pointer(0, 0, 1);
    assert!(d.grab == Some(Grab::Content(p)));
}

#[test]
fn outside_chord_keeps_other_tasks_grab() {
    let (mut d, a) = one_window();
    let b = d.create(2, 100, 50).unwrap();
    to_at(&mut d, (120, 140));
    d.pointer(0, 0, 1);
    assert!(d.grab == Some(Grab::Content(a)));
    let menu = d.create_child(2, b, WS_MENU, [0, 0, 80, 40]).unwrap();
    events(&mut d, a);
    d.pointer(0, 0, 3);
    assert!(d.window(menu).is_none());
    assert!(d.grab == Some(Grab::Content(a)));
    d.pointer(0, 0, 2);
    d.pointer(0, 0, 0);
    assert!(matches!(
        events(&mut d, a).as_slice(),
        [Event::Pointer { buttons: 0, .. }]
    ));
    assert!(d.grab.is_none());
    d.pointer(0, 0, 2);
    assert!(d.grab == Some(Grab::Content(a)));
    assert!(matches!(
        events(&mut d, a).last(),
        Some(Event::Pointer { buttons: 2, .. })
    ));
}

#[test]
fn stale_child_id_misses_reused_slot() {
    let (mut d, p) = one_window();
    let r = [0, 0, 8, 8];
    let old = d.create_child(1, p, WS_MENU, r).unwrap();
    let old_id = d.window(old).unwrap().id;
    assert_eq!(d.slot(old_id), Some(old));
    d.close(old);
    let new = d.create_child(1, p, WS_CHILD, r).unwrap();
    assert_eq!(new, old);
    assert_eq!(d.slot(old_id), None);
    assert_eq!(d.slot(d.window(new).unwrap().id), Some(new));
}

#[test]
fn transient_group() {
    let (mut d, p) = one_window();
    let r = [-10, 8, 72, 40];
    for (owner, parent, kind, rect) in [
        (2, p, WS_MODAL, r),
        (1, 99, WS_CHILD, r),
        (1, p, 0, r),
        (1, p, WS_CHILD, [0, 0, -1, 1]),
        (1, p, WS_CHILD, [0, 0, 1, 2049]),
    ] {
        assert_eq!(d.create_child(owner, parent, kind, rect), Err(E_INVAL));
    }
    assert_eq!(d.pixels, 5000);
    assert!(!d.pending(p));
    let c = d.create_child(1, p, WS_CHILD, r).unwrap();
    assert_eq!(geometry(&d, c), (93, 132, 72, 40));
    assert_eq!(d.focus(), Some(p));
    assert_eq!(d.tasks(), [(p, 1)]);
    for slot in [p, c] {
        assert_eq!(d.create_child(1, slot, WS_MODAL, r), Err(E_INVAL));
    }
    d.move_to(p, 120, 90);
    assert_eq!(geometry(&d, c), (113, 122, 72, 40));
    let other = d.create(2, 50, 50).unwrap();
    d.set_focus(Some(p));
    assert_eq!(d.z, [other, p, c]);
    d.minimise(c);
    assert_eq!(d.focus(), Some(other));
    assert!(!d.shown(p) && !d.shown(c));
    d.set_focus(Some(p));
    assert!(d.shown(p) && d.shown(c));
    d.close(p);
    assert_eq!(d.focus(), Some(other));
    assert_eq!(d.pixels, 2500);
    assert_eq!(d.z, [other]);
    assert!(d.slot(2).is_none());
}

#[test]
fn child_bounds_and_id_exhaustion() {
    let (mut d, p) = one_window();
    let rect = [i32::MAX, i32::MIN, 16, 8];
    d.minimise(p);
    assert_eq!(d.create_child(1, p, WS_CHILD, rect), Err(E_INVAL));
    d.set_focus(Some(p));
    let c = d.create_child(1, p, WS_CHILD, rect).unwrap();
    assert_eq!(geometry(&d, c), (616, 0, 16, 8));
    d.close(c);
    d.next_id = u32::MAX;
    assert_eq!(d.create_child(1, p, WS_MENU, rect), Err(E_LIMIT));
    assert_eq!(d.pixels, 5000);
    assert_eq!(d.focus(), Some(p));
}

#[test]
fn modal_and_menu_input() {
    let (mut d, p) = one_window();
    to_at(&mut d, (110, 130));
    d.pointer(0, 0, 1);
    let r = [60, 10, 120, 60];
    let c = d.create_child(1, p, WS_MODAL, r).unwrap();
    d.pointer(0, 0, 0);
    assert!(matches!(
        events(&mut d, p).as_slice(),
        [.., Event::Pointer { buttons: 0, .. }, Event::Focus(false)]
    ));
    d.set_focus(Some(p));
    to_at(&mut d, (101, 135));
    assert!(d.hit().is_none());
    assert_eq!(d.cursor(), Cursor::Arrow);
    to_at(&mut d, (110, 130));
    d.pointer(0, 0, 1);
    d.pointer(0, 0, 0);
    d.wheel(1);
    d.key(65, 0);
    assert_eq!(
        events(&mut d, c),
        [Event::Focus(true), Event::Key { code: 65, mods: 0 }]
    );
    assert!(!d.pending(p));
    d.close(c);
    assert_eq!(events(&mut d, p), [Event::Focus(true)]);
    let menu = d.create_child(1, p, WS_MENU, r).unwrap();
    d.pointer(0, 0, 2);
    assert!(d.window(menu).is_none());
    assert_eq!(d.focus(), Some(p));
    d.pointer(0, 0, 3);
    d.pointer(0, 0, 0);
    assert_eq!(events(&mut d, p), [Event::Focus(false), Event::Focus(true)]);
    let c = d.create_child(1, p, WS_MODAL, r).unwrap();
    to_at(&mut d, (175, 165));
    d.pointer(0, 0, 1);
    assert!(d.grab == Some(Grab::Content(c)));
    d.close(p);
    assert!(d.grab.is_none());
    assert_eq!(d.focus(), None);
    assert_eq!(d.pixels, 0);
}

/// GUI8: each border and corner resizes, with the opposite edges kept, and shows its shape.
#[test]
fn resize_from_every_edge_and_corner() {
    use Cursor::*;
    let cases = [
        ((101, 140), (-10, 0), (90, 100, 110, 50), Ew), // left
        ((205, 140), (10, 0), (100, 100, 110, 50), Ew), // right
        ((150, 101), (0, -10), (100, 90, 100, 60), Ns), // top
        ((150, 176), (0, 10), (100, 100, 100, 60), Ns), // bottom
        ((100, 100), (-10, -10), (90, 90, 110, 60), Nwse), // top left
        ((205, 176), (10, 10), (100, 100, 110, 60), Nwse), // bottom right
        ((205, 100), (10, -10), (100, 90, 110, 60), Nesw), // top right
        ((100, 176), (-10, 10), (90, 100, 110, 60), Nesw), // bottom left
        ((101, 110), (-10, -10), (90, 90, 110, 60), Nwse), // the left border near the top
        ((200, 101), (10, -10), (100, 90, 110, 60), Nesw), // the top edge near the right
        ((101, 175), (-10, 10), (90, 100, 110, 60), Nesw), // the left border near the bottom
        ((120, 110), (5, 5), (105, 105, 100, 50), Arrow), // the title bar still moves
    ];
    for (at, by, want, shape) in cases {
        let (mut d, a) = one_window();
        to_at(&mut d, at);
        assert_eq!(d.cursor(), shape, "{at:?}");
        d.pointer(0, 0, 1);
        d.pointer(by.0, by.1, 1);
        assert_eq!(d.cursor(), shape, "{at:?} held");
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, a), want, "{at:?}");
        let resized = (want.2, want.3) != (100, 50);
        let got = events(&mut d, a);
        assert_eq!(got.len(), usize::from(resized), "{at:?}");
    }
    // The top edge stops at the screen's top; a shrink from the left stops at the minimum
    // with the right edge kept.
    let (mut d, a) = one_window();
    put(&mut d, a, 100, 5);
    to_at(&mut d, (150, 6));
    d.pointer(0, 0, 1);
    d.pointer(0, -50, 1);
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, a), (100, 0, 100, 55));
    to_at(&mut d, (101, 40));
    d.pointer(0, 0, 1);
    d.pointer(200, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, a), (184, 0, MIN_W, 55));
    // The documented shortcut: a shrink from the left near the screen's right edge is held
    // by `move_to`, so the right edge moves in (from 706 to 692).
    let (mut d, a) = one_window();
    put(&mut d, a, 600, 100);
    to_at(&mut d, (601, 140));
    d.pointer(0, 0, 1);
    d.pointer(30, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, a), (640 - 24, 100, 70, 50));
    // On a frame under two corner zones wide the zones overlap, and the left one wins.
    let mut d = desk();
    let s = d.create(1, MIN_W, MIN_H).unwrap();
    put(&mut d, s, 100, 100);
    to_at(&mut d, (100 + 15, 100));
    assert_eq!(d.cursor(), Cursor::Nwse);
    // The buttons are not edges: the close button still asks to close.
    let (mut d, a) = one_window();
    let (bx, by, _, _) = d.window(a).unwrap().close_box().unwrap();
    to_at(&mut d, (bx + 2, by + 2));
    d.pointer(0, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(events(&mut d, a), [Event::Close]);
}

/// GUI8: an application's minimum size bounds the pointer's and the keyboard's resizes.
#[test]
fn minimum_size() {
    let (mut d, a) = one_window();
    for (s, w, h) in [
        (a, 0, 5),
        (a, 5, MAX_SIDE as u64 + 1),
        (a, u64::MAX, 5),
        (99, 10, 10),
        (3, 10, 10),
    ] {
        assert_eq!(d.set_min(s, w, h), Err(E_INVAL));
    }
    assert_eq!(d.window(a).unwrap().min, (MIN_W, MIN_H));
    d.set_min(a, 60, 40).unwrap();
    to_at(&mut d, (205, 176));
    d.pointer(0, 0, 1);
    d.pointer(-100, -100, 1);
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, a), (100, 100, 60, 40));
    d.key(K_LEFT, ALT | SHIFT);
    assert_eq!(geometry(&d, a), (100, 100, 60, 40));
    // From the top left, the bottom right corner stays.
    d.key(K_RIGHT, ALT | SHIFT);
    to_at(&mut d, (100, 100));
    d.pointer(0, 0, 1);
    d.pointer(50, 50, 1);
    d.pointer(0, 0, 0);
    assert_eq!(geometry(&d, a), (108, 100, 60, 40));
    // A window below its minimum is not grown by a shrink, and may grow.
    d.set_min(a, 1, 1).unwrap();
    d.key(K_LEFT, ALT | SHIFT);
    d.set_min(a, 200, 200).unwrap();
    d.key(K_UP, ALT | SHIFT);
    assert_eq!(geometry(&d, a), (108, 100, 52, 40));
    d.key(K_DOWN, ALT | SHIFT);
    assert_eq!(geometry(&d, a).3, 48);
}

/// GUI8: the text bar over a text area, the busy mark over a window that leaves an event
/// unread, and the arrow elsewhere.
#[test]
fn cursor_shapes() {
    let (mut d, a) = one_window();
    let b = d.create(2, 40, 20).unwrap();
    put(&mut d, b, 300, 300);
    events(&mut d, b);
    switch(&mut d, ALT); // a has the focus again
    events(&mut d, a);
    events(&mut d, b);
    let (cx, cy) = (100 + BORDER, 100 + TITLE); // a's content
    to_at(&mut d, (10, 10));
    assert_eq!(d.cursor(), Cursor::Arrow);
    to_at(&mut d, (cx + 15, cy + 15));
    assert_eq!(d.cursor(), Cursor::Arrow);
    for bad in [[MAX_SIDE as u64 + 1, 0, 1, 1], [0, 0, 1, u64::MAX]] {
        assert_eq!(d.set_text_area(a, bad), Err(E_INVAL));
    }
    assert_eq!(d.set_text_area(99, [0, 0, 1, 1]), Err(E_INVAL));
    d.set_text_area(a, [10, 10, 20, 10]).unwrap();
    assert_eq!(d.cursor(), Cursor::Text);
    to_at(&mut d, (cx + 5, cy + 15));
    assert_eq!(d.cursor(), Cursor::Arrow);
    // A press in the content that leaves the text area: the arrow; back over it, the bar.
    d.pointer(0, 0, 1);
    d.pointer(10, 0, 1);
    assert_eq!(d.cursor(), Cursor::Text);
    d.pointer(-200, 0, 1);
    assert_eq!(d.cursor(), Cursor::Arrow);
    d.pointer(0, 0, 0);
    events(&mut d, a);
    // The panel and an empty text area: the arrow.
    to_at(&mut d, (cx + 15, 480 - 2));
    assert_eq!(d.cursor(), Cursor::Arrow);
    d.set_text_area(a, [0, 0, 0, 0]).unwrap();
    to_at(&mut d, (cx + 15, cy + 15));
    assert_eq!(d.cursor(), Cursor::Arrow);
    events(&mut d, a);
    // Busy: an event that has waited `BUSY_MS` unread; reading it ends the mark. Hover
    // events queue too, so b's application, which reads nothing, is busy under the pointer.
    d.set_time(5000);
    d.key(u32::from(b'k'), 0);
    d.set_time(5000 + BUSY_MS - 1);
    assert_eq!(d.cursor(), Cursor::Arrow);
    d.set_time(5000 + BUSY_MS);
    assert_eq!(d.cursor(), Cursor::Busy);
    to_at(&mut d, (101, 140)); // an edge of a busy window still resizes
    assert_eq!(d.cursor(), Cursor::Ew);
    to_at(&mut d, (cx + 15, cy + 15));
    events(&mut d, a);
    assert_eq!(d.cursor(), Cursor::Arrow);
    to_at(&mut d, (310, 335));
    d.set_time(9000);
    assert_eq!(d.cursor(), Cursor::Busy);
    // A move shows the arrow, also over a busy window.
    to_at(&mut d, (310, 310));
    d.pointer(0, 0, 1);
    assert_eq!(d.cursor(), Cursor::Arrow);
    d.pointer(0, 0, 0);
}

/// GUI8: each shape drawn, and composition by damage equal to a full one at scales 1 and 2.
#[test]
fn cursor_composition() {
    for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut d = Desk::new(w, h, scale);
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        let a = d.create(1, 100, 50).unwrap();
        put(&mut d, a, 100, 100);
        d.set_text_area(a, [0, 0, 100, 50]).unwrap();
        d.compose(&mut s);
        let k = scale;
        // A point of each shape left of its hot spot: black for all but the arrow, which
        // is drawn right of the pointer.
        for (at, shape, off) in [
            ((10, 10), Cursor::Arrow, (1, 1)),
            ((101, 140), Cursor::Ew, (-6, 0)),
            ((150, 101), Cursor::Ns, (0, 6)),
            ((100, 100), Cursor::Nwse, (-5, -5)),
            ((205, 100), Cursor::Nesw, (5, -5)),
            ((150, 150), Cursor::Text, (-3, -7)),
        ] {
            to_at(&mut d, at);
            assert_eq!(d.cursor(), shape);
            d.compose(&mut s).unwrap();
            let (x, y) = ((at.0 + off.0) as usize * k, (at.1 + off.1) as usize * k);
            assert_eq!(s.get(x, y), 0, "{shape:?} at scale {scale}");
            assert_eq!(
                s.get(at.0 as usize * k + k - 1, at.1 as usize * k),
                if shape == Cursor::Arrow { 0 } else { 0xFF_FFFF },
                "{shape:?}"
            );
        }
        // The busy mark comes with time alone, with no motion.
        d.set_time(100);
        d.key(u32::from(b'k'), 0);
        d.compose(&mut s);
        d.set_time(100 + BUSY_MS);
        assert_eq!(d.cursor(), Cursor::Busy);
        d.compose(&mut s).unwrap();
        assert_eq!(s.get(145 * k, 144 * k), 0, "the hourglass's top");
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash(), "scale {scale}");
    }
}

/// GUI23: every global key has a name and a label that fit the key list's columns.
#[test]
fn key_names() {
    assert_eq!(key_name(ALT | SHIFT, 9), b"Alt+Shift+Tab");
    assert_eq!(key_name(SUPER, 0x6B), b"Super+K");
    assert_eq!(key_name(CTRL, K_RIGHT), b"Ctrl+Right");
    assert_eq!(key_name(0, 0x7F), b"?");
    for &(mods, code, act) in GLOBAL_KEYS {
        let name = key_name(mods, code);
        assert!(!name.ends_with(b"?") && name.len() <= KEY_COLS, "{name:?}");
        assert!(act.label().len() <= LABEL_COLS, "{act:?}");
    }
    // Each row says something different, so no two keys read alike unless they act alike.
    for (i, g) in GLOBAL_KEYS.iter().enumerate() {
        for h in &GLOBAL_KEYS[..i] {
            assert!(
                g.2.label() != h.2.label() || g.2 == h.2,
                "{:?} {:?}",
                g.2,
                h.2
            );
        }
    }
}

#[test]
fn product_launcher_reserves_agent_after_hiding_tasks() {
    let mut d = desk();
    // The product adds AgentPanel after the listed ones and drops Tasks, once only.
    let mut apps = vec![TASKS.to_vec(), b"Settings".to_vec()];
    d.set_apps(apps.clone(), true);
    assert_eq!(d.apps(), names(&[b"Settings", AGENT_PANEL]));
    apps.insert(1, AGENT_PANEL.to_vec());
    d.set_apps(apps, true);
    assert_eq!(d.apps(), names(&[AGENT_PANEL, b"Settings"]));
}

/// GUI27: Ctrl+Shift+Esc queues the task manager even when the launcher does not list it,
/// closes the launcher and reaches no window; other modifiers on Esc stay the window's.
#[test]
fn task_manager_key() {
    let (mut d, a, b) = shell_desk();
    assert_eq!(key_name(CTRL | SHIFT, 0x1B), b"Ctrl+Shift+Esc");
    // The drawer lists it only as the system action `Task manager`.
    let mut many: Vec<Vec<u8>> = (0..30).map(|i| alloc::vec![b'a' + i as u8]).collect();
    many.insert(0, TASKS.to_vec());
    d.set_apps(many, false);
    assert!(d.apps().len() == 30 && !d.apps().iter().any(|a| a == TASKS));
    d.key(0x1B, CTRL | SHIFT);
    assert_eq!(d.take_launch(), Some(TASKS.to_vec()));
    d.set_apps(names(&[b"Gone", b"Notes", b"Pad"]), false);
    d.key(u32::from(b' '), ALT);
    d.key(0x1B, CTRL | SHIFT);
    assert_eq!((d.chrome(), d.take_launch()), (None, Some(TASKS.to_vec())));
    d.key(0x1B, CTRL);
    d.key(0x1B, SHIFT | ALT);
    assert_eq!(d.take_launch(), None);
    assert!(events(&mut d, a).is_empty());
    let keys: Vec<_> = events(&mut d, b)
        .into_iter()
        .filter(|e| matches!(e, Event::Key { .. }))
        .collect();
    assert_eq!(
        keys,
        [
            Event::Key {
                code: 0x1B,
                mods: CTRL
            },
            Event::Key {
                code: 0x1B,
                mods: SHIFT | ALT
            }
        ]
    );
    for _ in 0..=LAUNCH_MAX {
        d.key(0x1B, CTRL | SHIFT);
    }
    assert_eq!(core::iter::from_fn(|| d.take_launch()).count(), LAUNCH_MAX);
    assert_eq!(d.notice(), b"launches are waiting");
}

/// GUI23: Super+K shows the key list, which takes the keys and closes like the agent area.
#[test]
fn key_list_opens_and_closes() {
    let (mut d, _a, b) = shell_desk();
    d.key(0x6B, SUPER);
    assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Keys), None));
    d.key(u32::from(b'x'), 0);
    d.key(K_DOWN, 0);
    assert_eq!(d.chrome(), Some(Chrome::Keys));
    d.key(0x1B, 0);
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    assert_eq!(
        events(&mut d, b),
        [Event::Focus(false), Event::Focus(true)],
        "a key reached the window"
    );
    d.key(0x6B, SUPER);
    d.key(0x6B, SUPER);
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    events(&mut d, b);
    // Super+Shift+K is no global key.
    d.key(0x4B, SUPER | SHIFT);
    assert_eq!(d.chrome(), None);
    assert_eq!(
        events(&mut d, b),
        [Event::Key {
            code: 0x4B,
            mods: SUPER | SHIFT
        }]
    );
    // Another global key goes from the list to its own shell element.
    d.key(0x6B, SUPER);
    d.key(u32::from(b' '), SUPER);
    assert_eq!(d.chrome(), Some(Chrome::Launcher));
    d.key(0x6B, SUPER);
    assert_eq!(d.chrome(), Some(Chrome::Keys));
    // A press inside keeps it, a press outside closes it.
    let (x, y, w, h) = d.popup().unwrap();
    to_at(&mut d, (x + w / 2, y + h / 2));
    d.pointer(0, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.chrome(), Some(Chrome::Keys));
    to_at(&mut d, (x - 2, y));
    d.pointer(0, 0, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.chrome(), None);
}

/// GUI23: the list holds every row on the smallest screens of the tests, at scales 1 and
/// 2, and is drawn with text, by damage as a full composition draws it.
#[test]
fn key_list_drawn() {
    for (w, h, scale) in [(640, 480, 1), (1280, 960, 2), (1920, 1080, 2)] {
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut d = Desk::new(w, h, scale);
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        d.compose(&mut s);
        d.key(0x6B, SUPER);
        d.compose(&mut s).unwrap();
        let (x, y, bw, bh) = d.popup().unwrap();
        assert!(x >= 0 && y >= 0 && x + bw <= d.w && y + bh <= d.h - PANEL);
        let k = scale;
        let at = |s: &Surface, lx: i64, ly: i64| s.get(lx as usize * k, ly as usize * k);
        assert_eq!(at(&s, x + bw - 12, y + 4), ui::BG, "scale {scale}");
        let mut colours = alloc::collections::BTreeSet::new();
        for ly in y + HEADER..y + bh - 6 {
            for lx in x + 12..x + bw - 12 {
                colours.insert(at(&s, lx, ly));
            }
        }
        assert!(colours.len() >= 8, "{} colours", colours.len());
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash(), "scale {scale}");
        // Closing it repaints the desk beneath.
        d.key(0x1B, 0);
        d.compose(&mut s).unwrap();
        assert_ne!(at(&s, x + bw - 12, y + 4), ui::BG);
    }
}

fn row(name: &[u8]) -> usize {
    Bindings::row(name).unwrap()
}

/// GUI55: a key goes to one row only; a remap keeps Super or Alt; a refusal changes nothing.
#[test]
fn gui55_bindings_refuse_conflicts() {
    let mut b = Bindings::default();
    let j = (SUPER, u32::from(b'j'));
    assert_eq!(b.set(row(b"keys"), Some(j)), Ok(true));
    assert_eq!(b.set(row(b"keys"), Some(j)), Ok(false));
    let before = b.clone();
    // Another desk row's key, an application's key, a key without a short name, a fixed row.
    assert_eq!(b.set(row(b"close"), Some(j)), Err(E_EXIST));
    assert_eq!(b.set(row(b"close"), Some((SUPER, K_UP))), Err(E_EXIST));
    assert_eq!(
        b.set(row(b"close"), Some((CTRL, u32::from(b'c')))),
        Err(E_INVAL)
    );
    assert_eq!(
        b.set(row(b"close"), Some((0, u32::from(b'q')))),
        Err(E_INVAL)
    );
    assert_eq!(b.set(row(b"close"), Some((SHIFT, K_PRINT))), Err(E_INVAL));
    assert_eq!(b.set(row(b"close"), Some((SUPER, 0x200))), Err(E_INVAL));
    let long = (SUPER | CTRL | ALT | SHIFT, K_PRINT);
    assert_eq!(b.set(row(b"close"), Some(long)), Err(E_INVAL));
    assert_eq!(b.set(row(b"next"), Some((SUPER, 9))), Err(E_INVAL));
    // The switcher's keys stay its own, and its rows stay fixed.
    assert_eq!(b.set(row(b"close"), Some((ALT, 9))), Err(E_EXIST));
    assert_eq!(b.set(row(b"close"), Some((ALT | SHIFT, 9))), Err(E_EXIST));
    let q = (ALT | SHIFT, u32::from(b'Q'));
    assert_eq!(b.set(row(b"previous"), Some(q)), Err(E_INVAL));
    assert_eq!(b.set(row(b"next"), None), Ok(false));
    assert!(Bindings::fixed(row(b"next")) && Bindings::fixed(row(b"previous")));
    // Only its own default may lack Super or Alt.
    assert_eq!(b.set(row(b"tasks"), Some((0, K_PRINT))), Err(E_INVAL));
    assert_eq!(
        b.set(row(b"screen"), Some((CTRL | SHIFT, 0x1B))),
        Err(E_INVAL)
    );
    assert_eq!(b.set(KEY_ROWS, None), Err(E_INVAL));
    assert_eq!(b, before);
    // The freed Super+K can go to Close; then Keys cannot return to its default.
    assert_eq!(b.set(row(b"close"), Some((SUPER, 0x6B))), Ok(true));
    assert_eq!(b.set(row(b"keys"), None), Err(E_EXIST));
    assert_eq!(b.set(row(b"close"), None), Ok(true));
    assert_eq!(b.set(row(b"keys"), None), Ok(true));
    assert_eq!(b, Bindings::default());
    // Alt alone is enough, and Print moves back to its own default.
    assert_eq!(
        b.set(row(b"screen"), Some((ALT, u32::from(b's')))),
        Ok(true)
    );
    assert_eq!(b.set(row(b"screen"), Some((0, K_PRINT))), Ok(true));
    // Defaults keep Super or Alt except Print Screen and Ctrl+Shift+Esc.
    for r in 0..KEY_ROWS {
        let (mods, code) = Bindings::default().key(r);
        assert!(mods & (SUPER | ALT) != 0 || code == K_PRINT || code == 0x1B);
        assert!(KEY_NAMES[r].len() <= 10, "{:?}", KEY_NAMES[r]);
    }
}

/// GUI55: lines of the file. Bad lines keep their row's default; shared keys go back.
#[test]
fn gui55_bindings_load() {
    let mut swapped = Bindings::default();
    // A swap passes through a free key, and loads although each line alone conflicts.
    swapped
        .set(row(b"close"), Some((SUPER, u32::from(b'q'))))
        .unwrap();
    swapped.set(row(b"keys"), Some((SUPER, 0x77))).unwrap();
    swapped.set(row(b"close"), Some((SUPER, 0x6B))).unwrap();
    let text = swapped.encode();
    assert_eq!(text, b"key.close=Super+K\nkey.keys=Super+W\n");
    assert_eq!(Bindings::load(&text), swapped);
    for n in 0..text.len() {
        // A cut line keeps its default, so close's override goes back: no shared key.
        let cut = Bindings::load(&text[..n]);
        assert_eq!(cut, Bindings::default(), "cut at {n}");
        let keys: Vec<_> = (0..KEY_ROWS).map(|r| cut.key(r)).collect();
        for (i, k) in keys.iter().enumerate() {
            assert!(!keys[..i].contains(k), "cut at {n}");
        }
    }
    let j = (SUPER, u32::from(b'j'));
    let mut want = Bindings::default();
    want.set(row(b"keys"), Some(j)).unwrap();
    for bad in [
        &b"key.keys=Super+J\nkey.keys=Super+L\n"[..], // a row twice: the first
        b"key.keys=Super+J\nkey.snap_left=Super+L\n", // out of row order
        b"key.keys=Super+J\nkey.nope=Super+L\nkey.next=Super+N\nkey.close=Ctrl+C\n",
        b"key.keys=Super+J\nkey.close=super+x\nkey.close\nkey.screen=\n\nrubbish",
        b"key.keys=Super+J\nkey.close=Super+J\n", // close's override goes back
        // A stale key that a later row's default now holds (Files' Super+E) goes back.
        b"key.close=Super+E\nkey.keys=Super+J\n",
        // NUL, control and non-ASCII bytes name no key and no row.
        b"key.keys=Super+J\nkey.screen=Alt+\0\nkey.window=Alt+\x01\nkey.tasks=Alt+\xC3\xA9\n",
        b"key.keys=Super+J\nkey.agent\0=Super+T\nkey.ag\xC3\xA9nt=Super+T\n",
    ] {
        assert_eq!(Bindings::load(bad), want, "{:?}", core::str::from_utf8(bad));
    }
}

/// GUI55: the desk acts on the keys as set. A key no row has, or an application's key,
/// reaches the focused window; a change takes effect at the next press, Super held or not.
#[test]
fn gui55_desk_routes_bound_keys() {
    let (mut d, _a, b) = shell_desk();
    let mut keys = Bindings::default();
    keys.set(row(b"keys"), Some((SUPER, u32::from(b'j'))))
        .unwrap();
    d.set_keys(&keys);
    d.key(0x6B, SUPER);
    d.key(u32::from(b'c'), CTRL);
    assert_eq!(
        events(&mut d, b),
        [
            Event::Key {
                code: 0x6B,
                mods: SUPER
            },
            Event::Key {
                code: u32::from(b'c'),
                mods: CTRL
            }
        ]
    );
    d.key(u32::from(b'j'), SUPER);
    assert_eq!(d.chrome(), Some(Chrome::Keys));
    // Super stays down while the settings return to the defaults.
    d.set_keys(&Bindings::default());
    d.key(u32::from(b'j'), SUPER);
    assert_eq!(d.chrome(), Some(Chrome::Keys));
    d.key(0x6B, SUPER);
    assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    events(&mut d, b);
    d.key(u32::from(b'j'), SUPER);
    assert_eq!(
        events(&mut d, b),
        [Event::Key {
            code: u32::from(b'j'),
            mods: SUPER
        }]
    );
    // The interaction guide's launch keys.
    for (code, app) in [(10, TERMINAL), (0x65, FILES), (0x69, SETTINGS)] {
        d.key(code, SUPER);
        assert_eq!(d.take_launch().as_deref(), Some(app));
    }
    d.key(0x61, SUPER);
    assert_eq!(d.chrome(), Some(Chrome::Agent));
    d.set_apps(names(&[b"Pad", AGENT_PANEL]), true);
    d.key(0x1B, 0);
    d.key(0x61, SUPER);
    assert_eq!(d.take_launch().as_deref(), Some(AGENT_PANEL));
    assert!(
        events(&mut d, b)
            .iter()
            .all(|e| !matches!(e, Event::Key { .. }))
    );
}

/// GUI55: a key list taller than the desk scrolls with Up and Down, within its rows.
#[test]
fn gui55_key_list_scrolls() {
    let mut d = desk();
    d.key(0x6B, SUPER);
    let shown = d.key_rows();
    assert!(shown < KEY_ROWS);
    assert_eq!(d.popup().unwrap().3, keys_box(shown).1);
    d.key(K_UP, 0);
    assert_eq!(d.keys_top, 0);
    for _ in 0..KEY_ROWS {
        d.key(K_DOWN, 0);
    }
    assert_eq!(d.keys_top, KEY_ROWS - shown);
    d.key(K_UP, 0);
    assert_eq!(d.keys_top, KEY_ROWS - shown - 1);
    d.key(0x1B, 0);
    d.key(0x6B, SUPER);
    assert_eq!(d.keys_top, 0);
    let big = Desk::new(1920, 1080, 1);
    assert_eq!(big.key_rows(), KEY_ROWS);
}
