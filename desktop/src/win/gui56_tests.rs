use super::*;
use alloc::vec;

fn v(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

/// A desk with Edit, Files and Term installed, an Edit window and a Term window.
/// A complete scan, as the kernel passes it (`listed`).
fn listed(d: &mut Desk, apps: &[&str]) {
    let apps: Vec<Vec<u8>> = apps.iter().map(|a| v(a)).collect();
    d.set_installed(&apps, Some(apps.clone()));
    d.set_apps(apps, false);
}

fn pinned_desk(w: usize, h: usize, k: usize) -> (Desk, usize, usize) {
    let mut d = Desk::new(w, h, k);
    listed(&mut d, &["Edit", "Files", "Term"]);
    let e = d.create(1, 40, 20).unwrap();
    d.set_app(e, b"Edit");
    let t = d.create(2, 40, 20).unwrap();
    d.set_app(t, b"Term");
    (d, e, t)
}

fn type_text(d: &mut Desk, s: &str) {
    for b in s.bytes() {
        d.key(u32::from(b), 0);
    }
}

/// Right-presses the panel entry `i` (from 1) and picks the menu row labelled `label`.
fn menu(d: &mut Desk, i: usize, label: &[u8]) {
    let (x, y, ..) = d.element(i).parts();
    let y = d.h - PANEL + y + 2;
    d.pointer(x + 4 - d.ptr.0, y - d.ptr.1, 2);
    d.pointer(0, 0, 0);
    assert_eq!(d.chrome(), Some(Chrome::Menu), "menu on entry {i}");
    let acts = &d.menu.as_ref().unwrap().acts;
    let row = acts.iter().position(|a| a.label() == label);
    let row = row.unwrap_or_else(|| panic!("no row {label:?}"));
    for _ in 0..row {
        d.key(K_DOWN, 0);
    }
    d.key(10, 0);
}

fn saved(d: &mut Desk) -> Vec<(&'static [u8], Vec<u8>)> {
    core::iter::from_fn(|| d.take_store()).collect()
}

fn row_of(d: &Desk, act: Do) -> usize {
    let acts = &d.menu.as_ref().unwrap().acts;
    acts.iter().position(|&a| a == act).unwrap()
}

#[test]
fn pin_reorder_unpin_and_launch() {
    let (mut d, e, t) = pinned_desk(640, 480, 1);
    assert_eq!(
        d.items(),
        [Item::Task(e), Item::Task(t)],
        "control: no pins"
    );
    menu(&mut d, 2, b"Pin to panel");
    assert_eq!(d.panel().pins(), [v("Term")]);
    assert_eq!(d.items(), [Item::Task(t), Item::Task(e)], "pins come first");
    assert_eq!(saved(&mut d), [(pins::PINS, v("pins=1\npin=Term\n"))]);
    assert!(saved(&mut d).is_empty(), "saved once");
    // Files is pinned from the drawer's tile menu (Shift+Enter): no window, so a launch button.
    d.key(u32::from(b' '), ALT);
    assert_eq!(d.chrome(), Some(Chrome::Launcher));
    type_text(&mut d, "fil");
    d.key(10, SHIFT);
    assert_eq!(d.chrome(), Some(Chrome::Menu));
    assert_eq!(d.menu.as_ref().unwrap().app, v("Files"));
    d.key(K_DOWN, 0);
    d.key(10, 0);
    assert_eq!(d.items(), [Item::Task(t), Item::Pin(1), Item::Task(e)]);
    menu(&mut d, 2, b"Move left");
    assert_eq!(d.panel().pins(), [v("Files"), v("Term")]);
    // A stale menu: opened on Term, Term unpinned meanwhile, then Move right.
    let x = d.element(2).parts().0;
    d.item_menu(Item::Task(t), x);
    let right = row_of(&d, Do::Right);
    d.panel.unpin(b"Term");
    d.menu_do(right);
    assert_eq!(d.panel().pins(), [v("Files")], "nothing moved");
    // The pin's button launches.
    saved(&mut d);
    let (px, py, ..) = d.element(1).parts();
    d.pointer(px + 4 - d.ptr.0, d.h - PANEL + py + 2 - d.ptr.1, 1);
    d.pointer(0, 0, 0);
    assert_eq!(d.take_launch(), Some(v("Files")));
    // Unpinning a running application leaves its window an ordinary task.
    d.panel.pin(b"Edit").unwrap();
    assert_eq!(d.items(), [Item::Pin(0), Item::Task(e), Item::Task(t)]);
    assert_eq!(d.item_count(), 3, "the count layout uses");
    menu(&mut d, 2, b"Unpin");
    assert_eq!(d.items(), [Item::Pin(0), Item::Task(e), Item::Task(t)]);
    assert_eq!(d.panel().pins(), [v("Files")]);
    assert!(d.window(e).is_some());
    assert_eq!(saved(&mut d), [(pins::PINS, v("pins=1\npin=Files\n"))]);
}

#[test]
fn pin_limit_and_unknown_application() {
    let (mut d, e, _) = pinned_desk(640, 480, 1);
    for i in 0..pins::PINS_MAX {
        d.panel.pin(alloc::format!("P{i}").as_bytes()).unwrap();
    }
    let x = d.element(1).parts().0;
    d.item_menu(Item::Task(e), x);
    d.menu_do(row_of(&d, Do::Pin));
    assert_eq!(d.notice(), b"the panel holds 8 pins");
    assert!(!d.panel().pins().contains(&v("Edit")));
    assert!(saved(&mut d).is_empty(), "a refused pin saves nothing");
    // A window of no installed application offers neither Pin nor Open.
    let n = d.create(3, 20, 20).unwrap();
    d.item_menu(Item::Task(n), 0);
    assert_eq!(d.menu.as_ref().unwrap().acts, [Do::Close]);
}

#[test]
fn overflow_keeps_pins_reachable() {
    let mut d = Desk::new(400, 300, 1);
    let apps: Vec<Vec<u8>> = (0..pins::PINS_MAX)
        .map(|i| alloc::format!("A{i}").into_bytes())
        .collect();
    d.set_apps(apps.clone(), false);
    for a in &apps {
        d.panel.pin(a).unwrap();
    }
    let layout = d.layout();
    assert!(layout.visible < pins::PINS_MAX, "they do not all fit");
    d.activate(layout.buttons);
    assert_eq!(d.chrome(), Some(Chrome::More));
    for _ in 0..pins::PINS_MAX - 1 - layout.visible {
        d.key(K_DOWN, 0);
    }
    d.key(10, 0);
    let last = apps[pins::PINS_MAX - 1].clone();
    assert_eq!(d.take_launch(), Some(last), "the last pin");
}

#[test]
fn directory_membership_survives_failed_image_reads() {
    let dirs = vec![v("Edit"), v("Files")];
    let mut apps = dirs.clone();
    crate::app::catalogue(&mut apps, |a| a != b"Edit").unwrap();
    let mut d = Desk::new(640, 480, 1);
    d.set_installed(&apps, Some(dirs.clone()));
    let mut panel = Panel::default();
    panel.pin(b"Edit").unwrap();
    panel.record(b"Edit", b"w/a.txt");
    d.set_panel(panel.clone());
    assert!(!d.is_installed(b"Edit"));
    assert_eq!(d.panel(), &panel);
    d.set_installed(&dirs, Some(dirs.clone()));
    assert!(d.is_installed(b"Edit"));
    assert_eq!(d.panel(), &panel);
    assert!(saved(&mut d).is_empty());
}

#[test]
fn confirmed_removal_survives_incomplete_refresh() {
    let overflow = (0..=crate::app::APP_DIRS)
        .map(|i| alloc::format!("A{i}").into_bytes())
        .collect::<Vec<_>>();
    for dirs in [None, Some(overflow)] {
        let (mut d, ..) = pinned_desk(640, 480, 1);
        for a in [b"Edit", b"Term"] {
            d.panel.pin(a).unwrap();
        }
        d.panel.record(b"Edit", b"w/a.txt");
        d.panel.record(b"Term", b"v/b.txt");
        let original = d.panel.clone();
        d.set_installed(&[], dirs.clone());
        assert_eq!(d.panel(), &original);
        assert!(saved(&mut d).is_empty());
        d.app_removed(b"Edit");
        d.set_installed(&[], dirs);
        assert_eq!(d.panel.pins(), [v("Term")]);
        assert_eq!(d.panel.recent(), [(v("Term"), v("v/b.txt"))]);
        assert_eq!(saved(&mut d).len(), 2);
        d.app_removed(b"Edit");
        assert!(saved(&mut d).is_empty());
    }
}

#[test]
fn pruning_an_idle_pin_dismisses_more_before_activation() {
    for click in [false, true] {
        let mut d = Desk::new(400, 300, 1);
        let apps = (0..pins::PINS_MAX)
            .map(|i| alloc::format!("A{i}").into_bytes())
            .collect::<Vec<_>>();
        for a in &apps {
            d.panel.pin(a).unwrap();
        }
        d.set_installed(&apps, Some(apps.clone()));
        d.activate(d.layout().buttons);
        assert_eq!(d.chrome(), Some(Chrome::More));
        let (x, y, ..) = d.popup().unwrap();
        if click {
            d.app_removed(&apps[0]);
        } else {
            d.set_installed(&apps[1..], Some(apps[1..].to_vec()));
        }
        assert!(d.layout().visible < d.item_count());
        assert_eq!(d.chrome(), None);
        if click {
            d.pointer(x + 10 - d.ptr.0, y + HEADER + 8 - d.ptr.1, 1);
            d.pointer(0, 0, 0);
        } else {
            d.key(10, 0);
        }
        assert_eq!(d.take_launch(), None);
    }
}

#[test]
fn stationary_release_and_shorter_launcher_repaint_at_both_scales() {
    for k in [1, 2] {
        let (w, h) = (640 * k, 480 * k);
        let (mut d, _, t) = pinned_desk(w, h, k);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        let win = d.window(t).unwrap();
        d.pointer(win.x + BORDER + 2 - d.ptr.0, win.y + TITLE + 2 - d.ptr.1, 1);
        assert!(d.grab == Some(Grab::Content(t)));
        let (x, y, ..) = d.element(1).parts();
        d.pointer(x + 4 - d.ptr.0, d.h - PANEL + y + 2 - d.ptr.1, 1);
        assert!(d.tip().is_none());
        d.compose(&mut s);
        d.pointer(0, 0, 0);
        assert!(d.tip().is_some());
        d.compose(&mut s).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash(), "scale {k}: stationary release");

        d.queue_launch(v("Edit\0w/a.txt"));
        d.set_chrome(Some(Chrome::Launcher));
        d.compose(&mut s);
        let old = d.drawer.count();
        d.set_installed(&[v("Term")], Some(vec![v("Term")]));
        assert!(
            d.drawer.count() < old,
            "the project and the row that clears go"
        );
        d.compose(&mut s).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash(), "scale {k}: shorter launcher");
    }
}

#[test]
fn removed_application_leaves_no_pin() {
    let (mut d, ..) = pinned_desk(640, 480, 1);
    d.panel.pin(b"Files").unwrap();
    d.panel.pin(b"Term").unwrap();
    d.queue_launch(v("Edit\0w/a.txt"));
    saved(&mut d);
    // An unreadable drive C or an overflowing catalogue: the launcher's list changes but
    // no complete scan arrives, so nothing goes.
    d.set_apps(vec![], false);
    d.set_apps(vec![v("Term")], false);
    assert_eq!(
        d.panel().pins().len(),
        2,
        "an incomplete scan removes nothing"
    );
    assert_eq!(d.panel().recent().len(), 1);
    assert!(saved(&mut d).is_empty());
    listed(&mut d, &["Term"]);
    assert_eq!(d.panel().pins(), [v("Term")]);
    assert!(d.panel().recent().is_empty());
    assert_eq!(
        saved(&mut d),
        [
            (pins::PINS, v("pins=1\npin=Term\n")),
            (pins::RECENT, v("recent=1\n"))
        ]
    );
    // The last application removed: a complete, empty scan leaves no pin.
    listed(&mut d, &[]);
    assert!(d.panel().pins().is_empty());
    assert_eq!(saved(&mut d), [(pins::PINS, v("pins=1\n"))]);
}

#[test]
fn stale_menus_pin_and_open_nothing_else() {
    let (mut d, e, _) = pinned_desk(640, 480, 1);
    // Pin: Edit is removed while its window's menu is open.
    d.item_menu(Item::Task(e), 0);
    let pin = row_of(&d, Do::Pin);
    listed(&mut d, &["Files", "Term"]);
    d.menu_do(pin);
    assert!(
        d.panel().pins().is_empty(),
        "a removed application is not pinned"
    );
    assert!(saved(&mut d).is_empty());
    // Open: the recent list changes while a project's menu is open.
    d.queue_launch(v("Term\0w/a.txt"));
    d.take_launch();
    d.launcher_menu(d.apps.len());
    assert_eq!(d.menu.as_ref().unwrap().recent, Some(v("w/a.txt")));
    let open = row_of(&d, Do::Open);
    d.queue_launch(v("Term\0w/b.txt")); // the same project, a newer file
    d.take_launch();
    d.menu_do(open);
    assert_eq!(d.take_launch(), None, "the older file is no longer listed");
    // Control: an unchanged list opens the listed file.
    d.launcher_menu(d.apps.len());
    d.menu_do(row_of(&d, Do::Open));
    assert_eq!(d.take_launch(), Some(v("Term\0w/b.txt")));
}

#[test]
fn recent_projects_and_clear_during_a_launch() {
    let (mut d, ..) = pinned_desk(640, 480, 1);
    assert!(d.queue_launch(v("Edit\0w/a.txt")));
    assert!(d.queue_launch(v("Edit")), "a name records nothing");
    assert_eq!(d.panel().recent(), [(v("Edit"), v("w/a.txt"))]);
    let file = v("recent=1\nrecent.Edit=w/a.txt\n");
    assert_eq!(saved(&mut d), [(pins::RECENT, file)]);
    // The drawer lists the applications, the project and the row that clears.
    d.key(u32::from(b' '), ALT);
    assert_eq!(d.drawer.selected(), Some(0));
    type_text(&mut d, "clear");
    d.key(10, 0);
    assert!(d.panel().recent().is_empty(), "Clear recent projects");
    assert_eq!(saved(&mut d), [(pins::RECENT, v("recent=1\n"))]);
    // The launches queued before the clear stay.
    assert_eq!(d.take_launch(), Some(v("Edit\0w/a.txt")));
    assert_eq!(d.take_launch(), Some(v("Edit")));
    // A recent row reopens its file.
    d.queue_launch(v("Term\0v/b.txt"));
    d.take_launch();
    d.key(u32::from(b' '), ALT);
    type_text(&mut d, "v/b");
    d.key(10, 0);
    assert_eq!(d.take_launch(), Some(v("Term\0v/b.txt")));
}

#[test]
fn reboot_restores_the_panel() {
    let (mut d, ..) = pinned_desk(640, 480, 1);
    d.panel.pin(b"Term").unwrap();
    d.panel.pin(b"Files").unwrap();
    d.queue_launch(v("Edit\0w/a.txt"));
    let (p, r) = (d.panel.encode_pins(), d.panel.encode_recent());
    let mut loaded = Panel::default();
    loaded.load_pins(&p);
    loaded.load_recent(&r);
    let (mut n, ..) = pinned_desk(640, 480, 1);
    n.set_panel(loaded);
    assert_eq!(n.items(), d.items());
    assert_eq!(n.panel(), d.panel());
    assert!(
        saved(&mut n).is_empty(),
        "nothing to prune, nothing written"
    );
    // A pin of an application removed while off goes at start-up, and that is saved.
    let mut gone = Panel::default();
    gone.load_pins(b"pins=1\npin=Gone\npin=Term\n");
    n.set_panel(gone);
    assert_eq!(n.panel().pins(), [v("Term")]);
    assert_eq!(saved(&mut n), [(pins::PINS, v("pins=1\npin=Term\n"))]);
}

#[test]
fn attention_until_focus() {
    let (mut d, e, t) = pinned_desk(640, 480, 1);
    assert_eq!(d.focus(), Some(t));
    d.attention(2);
    assert!(!d.wants_attention(t), "control: the focused window");
    d.attention(1);
    assert!(d.wants_attention(e));
    d.set_focus(Some(e));
    assert!(!d.wants_attention(e));
}

#[test]
fn tip_and_attention_by_damage_at_both_scales() {
    for k in [1, 2] {
        let (mut d, e, _) = pinned_desk(640 * k, 480 * k, k);
        let long = b"A title much longer than the task button can show";
        d.set_title(e, long).unwrap();
        d.attention(1);
        let (w, h) = (640 * k, 480 * k);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        d.compose(&mut s);
        assert!(d.tip().is_none(), "control: no hover");
        let (x, y, ..) = d.element(1).parts();
        d.pointer(x + 4 - d.ptr.0, d.h - PANEL + y + 2 - d.ptr.1, 0);
        let (r, label) = d.tip().unwrap();
        assert_eq!(label, long);
        d.compose(&mut s);
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash(), "scale {k}: tip by damage");
        // Text in the tip: some pixel inside differs from its corner's background.
        let at = |x: i64, y: i64| s.get(x as usize * k, y as usize * k);
        let bg = at(r.0 + 2, r.1 + 2);
        let text = (r.1 + 3..r.1 + r.3 - 2).any(|y| (r.0 + 6..r.0 + 60).any(|x| at(x, y) != bg));
        assert!(text, "scale {k}: the tip has text");
        // The attention bar along the task's top, in the fault colour.
        assert_eq!(at(x + 10, d.h - PANEL + 5), ui::pal().fault);
        // Moving away removes it, by damage too.
        d.pointer(0, -200, 0);
        assert!(d.tip().is_none());
        d.compose(&mut s);
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash(), "scale {k}: tip removed by damage");
    }
}

#[test]
fn keyboard_menu_from_the_panel() {
    let (mut d, e, _) = pinned_desk(640, 480, 1);
    d.set_chrome(Some(Chrome::Panel(1)));
    assert_eq!(
        d.tip().unwrap().1,
        v("win 1"),
        "the focused untitled entry's tip"
    );
    d.key(K_UP, 0);
    assert_eq!(d.chrome(), Some(Chrome::Menu));
    assert_eq!(
        d.menu.as_ref().unwrap().window,
        Some(d.window(e).unwrap().id)
    );
    d.key(K_DOWN, 0);
    d.key(10, 0);
    assert_eq!(d.panel().pins(), [v("Edit")]);
}
