use super::*;
use alloc::string::String;
use alloc::vec;

fn events(d: &mut Desk, slot: usize) -> Vec<Event> {
    core::iter::from_fn(|| d.event(slot)).collect()
}

fn v(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

fn type_text(d: &mut Desk, s: &str) {
    for b in s.bytes() {
        d.key(u32::from(b), 0);
    }
}

fn shown(d: &Desk) -> Vec<Vec<u8>> {
    d.drawer.shown().map(<[u8]>::to_vec).collect()
}

/// A desk of `w` by `h` at `k` with `apps` and one window of owner 1, the drawer open.
fn open(w: usize, h: usize, k: usize, apps: &[&str]) -> (Desk, usize) {
    let mut d = Desk::new(w, h, k);
    d.set_apps(apps.iter().map(|a| v(a)).collect(), false);
    let a = d.create(1, 40, 20).unwrap();
    d.key(u32::from(b' '), SUPER);
    assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Launcher), None));
    (d, a)
}

/// `n` applications named `A00` to `A..`, so none holds another's name.
fn many(n: usize) -> Vec<String> {
    (0..n).map(|i| alloc::format!("A{i:02}")).collect()
}

fn press(d: &mut Desk, (x, y): (i64, i64), button: u32) {
    d.pointer(-4000, -4000, 0);
    d.pointer(x, y, 0);
    d.pointer(0, 0, button);
    d.pointer(0, 0, 0);
}

#[test]
fn typing_filters_at_once_ignoring_case_anywhere() {
    let (mut d, a) = open(640, 480, 1, &["Gone", "Notes", "Pad"]);
    // Control: the applications, then the system actions.
    assert_eq!(
        shown(&d),
        [
            v("Gone"),
            v("Notes"),
            v("Pad"),
            v("Settings"),
            v("Task manager"),
            v("Key list"),
            v("Power")
        ]
    );
    type_text(&mut d, "O");
    assert_eq!(
        shown(&d),
        [v("Gone"), v("Notes"), v("Power")],
        "inside the name, any case"
    );
    type_text(&mut d, "t");
    assert_eq!(
        (shown(&d), d.drawer.selected()),
        (vec![v("Notes")], Some(0))
    );
    d.key(10, 0);
    assert_eq!(d.take_launch(), Some(v("Notes")));
    assert_eq!(d.chrome(), None);
    // System actions: the task manager queues `Tasks`, the key list opens Super+K's list.
    d.key(u32::from(b' '), ALT);
    assert_eq!(d.drawer.query(), b"", "each opening starts empty");
    type_text(&mut d, "task");
    d.key(10, 0);
    assert_eq!(d.take_launch(), Some(TASKS.to_vec()));
    d.key(u32::from(b' '), ALT);
    type_text(&mut d, "KEY L");
    d.key(10, 0);
    assert_eq!(d.chrome(), Some(Chrome::Keys));
    d.key(0x1B, 0);
    // Backspace widens the search again.
    d.key(u32::from(b' '), ALT);
    type_text(&mut d, "padx");
    assert_eq!(d.drawer.count(), 0);
    d.key(8, 0);
    assert_eq!(shown(&d), [v("Pad")]);
    // Alt and Super keys type nothing; no key reaches the window.
    d.key(u32::from(b'q'), ALT);
    assert_eq!(d.drawer.query(), b"pad");
    let keys = events(&mut d, a)
        .into_iter()
        .filter(|e| matches!(e, Event::Key { .. }))
        .count();
    assert_eq!(keys, 0);
    // A whole name comes before longer ones that hold it, whatever the order.
    d.set_apps(vec![v("Padding"), v("PAD")], false);
    assert_eq!(shown(&d), [v("PAD"), v("Padding")]);
    d.key(8, 0);
    assert_eq!(
        shown(&d)[..2],
        [v("Padding"), v("PAD")],
        "control: listed order"
    );
}

#[test]
fn no_match_and_esc_clears_before_closing() {
    let (w, h) = (640, 480);
    let mut px = vec![0; w * h];
    let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
    let (mut d, a) = open(w, h, 1, &["Gone", "Notes", "Pad"]);
    d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
    type_text(&mut d, "zz");
    assert_eq!((d.drawer.count(), d.drawer.selected()), (0, None));
    // Enter and the arrows do nothing on an empty result.
    d.key(K_DOWN, 0);
    d.key(10, 0);
    assert_eq!(
        (d.take_launch(), d.chrome()),
        (None, Some(Chrome::Launcher))
    );
    d.compose(&mut s);
    // `NO_MATCH` is drawn: text colours below the field where the grid starts.
    let band = 68..84; // `NO_MATCH`'s line, from `drawer::GRID_Y` + 8
    let inked = band.flat_map(|y| (0..w).map(move |x| (x, y)));
    assert!(inked.into_iter().any(|(x, y)| s.get(x, y) != ui::BG));
    // Esc with text clears it and keeps the drawer; the next Esc closes it.
    d.key(0x1B, 0);
    assert_eq!(
        (d.chrome(), d.drawer.query(), d.drawer.count()),
        (Some(Chrome::Launcher), &b""[..], 7)
    );
    d.key(0x1B, 0);
    assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
}

#[test]
fn selection_moves_across_row_ends() {
    // 640 logical pixels: six columns; ten applications and four actions, 14 tiles.
    let names = many(10);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut d, _) = open(640, 480, 1, &names);
    assert_eq!(d.drawer_grid().0, 6);
    let keys = |d: &mut Desk, code: u32, n: usize| {
        for _ in 0..n {
            d.key(code, 0);
        }
        d.drawer.selected().unwrap()
    };
    assert_eq!(keys(&mut d, K_LEFT, 1), 0, "the first stops Left");
    assert_eq!(keys(&mut d, K_UP, 1), 0, "the first row stops Up");
    assert_eq!(keys(&mut d, K_RIGHT, 5), 5);
    assert_eq!(keys(&mut d, K_RIGHT, 1), 6, "Right goes on to the next row");
    assert_eq!(keys(&mut d, K_LEFT, 1), 5, "Left back to the row above");
    assert_eq!(keys(&mut d, K_DOWN, 1), 11);
    assert_eq!(
        keys(&mut d, K_DOWN, 1),
        13,
        "Down above a shorter last row: its last tile"
    );
    assert_eq!(keys(&mut d, K_DOWN, 1), 13, "the last row stops Down");
    assert_eq!(keys(&mut d, K_RIGHT, 1), 13, "the last tile stops Right");
    assert_eq!(keys(&mut d, K_UP, 1), 7);
    d.key(10, 0);
    assert_eq!(d.take_launch(), Some(v("A07")));
}

#[test]
fn more_than_one_screen_scrolls() {
    // 640x480: six columns of four rows, 24 tiles; 40 applications and four actions.
    let names = many(40);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut d, _) = open(640, 480, 1, &names);
    assert_eq!((d.drawer_grid(), d.drawer.count()), ((6, 4), 44));
    for _ in 0..3 {
        d.key(K_DOWN, 0);
    }
    assert_eq!((d.drawer.selected(), d.drawer.top()), (Some(18), 0));
    d.key(K_DOWN, 0);
    assert_eq!(
        (d.drawer.selected(), d.drawer.top()),
        (Some(24), 1),
        "row 5 scrolls in"
    );
    for _ in 0..10 {
        d.key(K_DOWN, 0);
    }
    assert_eq!((d.drawer.selected(), d.drawer.top()), (Some(42), 4));
    // The first row drawn is row 4: a press on the first tile shown launches entry 24.
    let (gx, ..) = drawer::grid(640, 480 - PANEL);
    let tile0 = (gx + 10, drawer::GRID_Y + 10);
    // The wheel scrolls; a selection scrolled out moves in its column to the nearest row shown.
    d.wheel(-1);
    assert_eq!((d.drawer.selected(), d.drawer.top()), (Some(24), 1));
    d.key(K_UP, 0);
    assert_eq!((d.drawer.selected(), d.drawer.top()), (Some(18), 1));
    d.wheel(-5);
    assert_eq!(
        (d.drawer.selected(), d.drawer.top()),
        (Some(18), 0),
        "still shown: stays"
    );
    d.wheel(5);
    assert_eq!(d.drawer.top(), 4, "the last row stops the wheel");
    assert_eq!(d.drawer.selected(), Some(24));
    d.key(10, 0);
    assert_eq!(
        d.take_launch(),
        Some(v("A24")),
        "Enter launches a shown tile"
    );
    d.key(u32::from(b' '), ALT);
    for _ in 0..10 {
        d.key(K_DOWN, 0);
    }
    // A press on the first tile shown, row 4: entry 24, A23 now that A24 comes first.
    press(&mut d, tile0, 1);
    assert_eq!(d.take_launch(), Some(v("A23")));
    // The bound of 17 is gone: the 40th application is listed and found.
    d.key(u32::from(b' '), ALT);
    type_text(&mut d, "a39");
    d.key(10, 0);
    assert_eq!(d.take_launch(), Some(v("A39")));
}

/// The panel's Agent button queues `AgentPanel` by name, whatever the drawer last showed.
#[test]
fn agent_button_launches_the_agent_panel() {
    let (mut d, _) = open(640, 480, 1, &["AgentPanel", "Gone", "Notes", "Pad"]);
    type_text(&mut d, "pad");
    d.key(10, 0);
    assert_eq!(d.take_launch(), Some(v("Pad")));
    // A stale query: typed, then closed by a press on the panel.
    d.key(u32::from(b' '), ALT);
    type_text(&mut d, "not");
    let agent = d.agent_index();
    d.activate(agent);
    assert_eq!((d.take_launch(), d.chrome()), (Some(v("AgentPanel")), None));
    d.activate(agent);
    assert_eq!(d.take_launch(), Some(v("AgentPanel")));
    // Control: without AgentPanel the placeholder opens and nothing is queued.
    d.set_apps(vec![v("Pad")], false);
    d.activate(agent);
    assert_eq!((d.take_launch(), d.chrome()), (None, Some(Chrome::Agent)));
}

#[test]
fn recent_launches_come_first_while_the_field_is_empty() {
    let (mut d, _) = open(640, 480, 1, &["Gone", "Notes", "Pad"]);
    type_text(&mut d, "pad");
    d.key(10, 0);
    d.key(u32::from(b' '), ALT);
    type_text(&mut d, "notes");
    d.key(10, 0);
    d.key(u32::from(b' '), ALT);
    assert_eq!(&shown(&d)[..3], [v("Notes"), v("Pad"), v("Gone")]);
    // A launch from elsewhere (a key, a pin) counts; an unlisted name and a file do not.
    d.queue_launch(v("Gone"));
    d.queue_launch(v("Other"));
    d.queue_launch(v("Pad\0w/a.txt"));
    assert_eq!(&shown(&d)[..3], [v("Gone"), v("Notes"), v("Pad")]);
    // A removed application leaves the list and the recent ones.
    d.set_apps(vec![v("Notes"), v("Pad")], false);
    assert_eq!(&shown(&d)[..2], [v("Notes"), v("Pad")]);
}

#[test]
fn install_and_removal_refresh_the_open_drawer() {
    let (mut d, _) = open(640, 480, 1, &["Gone", "Notes", "Pad"]);
    type_text(&mut d, "e");
    assert_eq!(&shown(&d)[..2], [v("Gone"), v("Notes")]);
    d.key(K_RIGHT, 0);
    d.key(K_RIGHT, 0);
    assert_eq!(d.drawer.selected(), Some(2), "Settings");
    // An install while the drawer is open: the field stays and the new name matches.
    d.set_apps(vec![v("Edit"), v("Gone"), v("Notes"), v("Pad")], false);
    assert_eq!(d.drawer.query(), b"e");
    assert_eq!(&shown(&d)[..3], [v("Edit"), v("Gone"), v("Notes")]);
    for _ in 0..3 {
        d.key(K_RIGHT, 0);
    }
    assert_eq!(d.drawer.selected(), Some(5));
    // A removal leaves fewer: the selection stays in the list.
    d.set_apps(Vec::new(), false);
    assert_eq!(
        shown(&d),
        [v("Settings"), v("Task manager"), v("Key list"), v("Power")]
    );
    assert_eq!(d.drawer.selected(), Some(3));
    // GUI20: the drawer's Power opens the power menu.
    d.key(10, 0);
    assert_eq!(d.chrome(), Some(Chrome::Power));
}

#[test]
fn presses_launch_open_menus_keep_or_close() {
    let (mut d, a) = open(640, 480, 1, &["Gone", "Notes", "Pad"]);
    d.set_installed(&[v("Gone"), v("Notes"), v("Pad")], None);
    let (gx, ..) = drawer::grid(640, 480 - PANEL);
    let tile = |i: i64| (gx + i * drawer::TILE_W + 10, drawer::GRID_Y + 10);
    // The field keeps the drawer.
    let f = d.drawer.field.r.parts();
    press(&mut d, (f.0 + 4, f.1 + 4), 1);
    assert_eq!(d.chrome(), Some(Chrome::Launcher));
    // The right button opens the tile's menu; a system action has none.
    press(&mut d, tile(4), 2);
    assert_eq!(d.chrome(), Some(Chrome::Launcher));
    press(&mut d, tile(1), 2);
    assert_eq!(d.chrome(), Some(Chrome::Menu));
    assert_eq!(d.menu.as_ref().unwrap().app, v("Notes"));
    d.key(0x1B, 0);
    // A press below the tiles closes the drawer; the window under it gets nothing.
    d.key(u32::from(b' '), ALT);
    events(&mut d, a);
    press(&mut d, (gx + 10, 400), 1);
    assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
    assert!(
        !events(&mut d, a)
            .iter()
            .any(|e| matches!(e, Event::Pointer { .. }))
    );
    // A left press on a tile launches it.
    d.key(u32::from(b' '), ALT);
    press(&mut d, tile(2), 1);
    assert_eq!((d.take_launch(), d.chrome()), (Some(v("Pad")), None));
    // The panel's Apps button closes it again.
    d.key(u32::from(b' '), ALT);
    press(&mut d, (10, 480 - PANEL / 2), 1);
    assert_eq!(d.chrome(), None);
}

/// Composition by damage equals a full composition with the drawer open (typed into,
/// scrolled, empty) and after it closes, at scales 1 and 2.
#[test]
fn drawer_damage_composes_like_a_full_frame() {
    for k in [1, 2] {
        let (w, h) = (640 * k, 480 * k);
        let names = many(40);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut d = Desk::new(w, h, k);
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        d.set_apps(names.iter().map(|a| v(a)).collect(), false);
        let a = d.create(1, 200, 100).unwrap();
        if let Some(win) = d.wins[a].as_mut() {
            win.x = 300;
        }
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.compose(&mut s);
        let mut same = |d: &mut Desk, what: &str| {
            d.compose(&mut s);
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {k}: {what}");
            f.hash()
        };
        let closed = same(&mut d, "closed");
        d.key(u32::from(b' '), SUPER);
        assert_ne!(same(&mut d, "open"), closed);
        type_text(&mut d, "A1");
        same(&mut d, "typed");
        d.key(0x1B, 0);
        for _ in 0..6 {
            d.key(K_DOWN, 0);
        }
        same(&mut d, "scrolled by keys");
        d.wheel(-1);
        same(&mut d, "scrolled by the wheel");
        type_text(&mut d, "zz");
        same(&mut d, "no match");
        d.key(0x1B, 0);
        d.key(0x1B, 0);
        assert_eq!(same(&mut d, "closed again"), closed);
    }
}
