use super::*;
use crate::sys::{POWER_COMPAT, POWER_OFF, POWER_RESTART, power_entry, power_request};

/// A desk with two windows, `Edit` focused on top of `Notes`.
fn two() -> (Desk, usize, usize) {
    let mut d = Desk::new(1280, 800, 1);
    let notes = d.create(1, 200, 100).unwrap();
    d.set_title(notes, b"Notes").unwrap();
    let edit = d.create(2, 200, 100).unwrap();
    d.set_title(edit, b"Edit").unwrap();
    while d.event(notes).is_some() {}
    while d.event(edit).is_some() {}
    (d, notes, edit)
}

fn press(d: &mut Desk, (x, y): (i64, i64)) {
    d.pointer(-4000, -4000, 0);
    d.pointer(x, y, 0);
    d.pointer(0, 0, 1);
    d.pointer(0, 0, 0);
}

/// The middle of the panel's Power button, in screen coordinates.
fn button(d: &Desk) -> (i64, i64) {
    let (x, y, w, h) = d.element(d.power_index()).parts();
    (x + w / 2, d.h - PANEL + y + h / 2)
}

#[test]
fn super_esc_opens_and_closes_and_the_focus_returns() {
    let (mut d, _, edit) = two();
    d.key(0x1B, SUPER);
    assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Power), None));
    assert_eq!(d.power_list.selected(), Some(0));
    // Reverse operation: Super+Esc again, or Esc, closes it with nothing queued.
    d.key(0x1B, SUPER);
    assert_eq!((d.chrome(), d.focus()), (None, Some(edit)));
    d.key(0x1B, SUPER);
    d.key(0x1B, 0);
    assert_eq!(
        (d.chrome(), d.focus(), d.take_launch()),
        (None, Some(edit), None)
    );
    // The key is fixed, as Alt+Tab is, and the key list shows it.
    let row = GLOBAL_KEYS.iter().position(|g| g.2 == Act::Power).unwrap();
    assert!(Bindings::fixed(row));
    assert_eq!(KEY_NAMES[row], b"power");
}

#[test]
fn each_choice_queues_its_request_without_unsaved_work() {
    for (row, kind) in [(0, POWER_OFF), (1, POWER_RESTART), (2, POWER_COMPAT)] {
        let (mut d, _, _) = two();
        d.key(0x1B, SUPER);
        for _ in 0..row {
            d.key(K_DOWN, 0);
        }
        d.key(u32::from(b'\n'), 0);
        assert_eq!(d.chrome(), None);
        let entry = d.take_launch().unwrap();
        assert_eq!(
            (entry.as_slice(), power_request(&entry)),
            (&power_entry(kind)[..], Some(kind))
        );
        assert_eq!(d.take_launch(), None);
    }
    // Cancel, the last row, queues nothing.
    let (mut d, _, edit) = two();
    d.key(0x1B, SUPER);
    for _ in 0..3 {
        d.key(K_DOWN, 0);
    }
    d.key(u32::from(b'\n'), 0);
    assert_eq!(
        (d.chrome(), d.focus(), d.take_launch()),
        (None, Some(edit), None)
    );
}

#[test]
fn unsaved_work_asks_first_and_cancel_keeps_the_session() {
    let (mut d, notes, edit) = two();
    d.set_unsaved(notes, 1).unwrap();
    d.key(0x1B, SUPER);
    d.key(u32::from(b'\n'), 0);
    // It asks, naming the window; nothing is queued yet.
    assert_eq!(
        (d.chrome(), d.power_asking()),
        (Some(Chrome::Power), Some(POWER_OFF))
    );
    assert_eq!(d.power_title(), b"Unsaved work in Notes");
    assert_eq!(d.take_launch(), None);
    // The question starts on Cancel: Enter closes the menu, both windows stay and the focus
    // returns.
    assert_eq!(d.power_list.selected(), Some(1));
    d.key(u32::from(b'\n'), 0);
    assert_eq!(
        (d.chrome(), d.focus(), d.take_launch()),
        (None, Some(edit), None)
    );
    assert!(d.window(notes).is_some() && d.window(edit).is_some());
    // Esc while asking cancels too.
    d.key(0x1B, SUPER);
    d.key(K_DOWN, 0);
    d.key(u32::from(b'\n'), 0);
    assert_eq!(d.power_asking(), Some(POWER_RESTART));
    d.key(0x1B, 0);
    assert_eq!((d.chrome(), d.take_launch()), (None, None));
    // The menu opens on its choices again, and `... anyway` queues the request.
    d.key(0x1B, SUPER);
    assert_eq!(
        (d.power_asking(), d.power_title()),
        (None, b"Power".to_vec())
    );
    d.key(u32::from(b'\n'), 0);
    // The declarer closes while the question is open: the title says so, Up and Enter go on.
    let (mut e, n2, _) = two();
    e.set_unsaved(n2, 1).unwrap();
    e.key(0x1B, SUPER);
    e.key(u32::from(b'\n'), 0);
    e.close(n2);
    assert_eq!(e.power_title(), b"No unsaved work now");
    e.key(K_UP, 0);
    e.key(u32::from(b'\n'), 0);
    assert_eq!(e.take_launch(), Some(power_entry(POWER_OFF).to_vec()));
    d.key(K_UP, 0);
    d.key(u32::from(b'\n'), 0);
    assert_eq!(d.take_launch(), Some(power_entry(POWER_OFF).to_vec()));
    // A declaration withdrawn (saved) means no question; closed windows are not asked about.
    d.set_unsaved(notes, 0).unwrap();
    d.set_unsaved(edit, 1).unwrap();
    d.close(edit);
    assert!(d.unsaved().is_empty());
    d.key(0x1B, SUPER);
    d.key(u32::from(b'\n'), 0);
    assert_eq!(d.take_launch(), Some(power_entry(POWER_OFF).to_vec()));
}

#[test]
fn the_declaration_is_checked() {
    let (mut d, notes, _) = two();
    assert_eq!(d.set_unsaved(notes, 2), Err(E_INVAL));
    assert_eq!(d.set_unsaved(MAX_WINDOWS + 1, 1), Err(E_INVAL));
    assert!(d.unsaved().is_empty());
    d.set_unsaved(notes, 1).unwrap();
    assert_eq!(d.unsaved(), [b"Notes".to_vec()]);
}

#[test]
fn panel_button_toggles_and_a_full_queue_refuses() {
    let (mut d, _, edit) = two();
    let at = button(&d);
    press(&mut d, at);
    assert_eq!(d.chrome(), Some(Chrome::Power));
    // The popup is above the panel and the button lies outside it.
    let (_, y, _, h) = d.popup().unwrap();
    assert!(y + h <= d.h - PANEL);
    let at = button(&d);
    press(&mut d, at);
    assert_eq!((d.chrome(), d.focus()), (None, Some(edit)));
    // By keyboard: Left from Apps reaches Agent, then Power.
    d.key(u32::from(b'p'), ALT);
    d.key(K_LEFT, 0);
    d.key(K_LEFT, 0);
    assert_eq!(d.chrome(), Some(Chrome::Panel(d.power_index())));
    d.key(u32::from(b' '), 0);
    assert_eq!(d.chrome(), Some(Chrome::Power));
    // A click on a row chooses it; with LAUNCH_MAX launches waiting it is refused with a notice.
    for _ in 0..LAUNCH_MAX {
        assert!(d.queue_launch(b"Notes".to_vec()));
    }
    let (x, y, ..) = d.popup().unwrap();
    press(&mut d, (x + 20, y + HEADER + 4 + ui::ROW / 2));
    assert_eq!(d.chrome(), None);
    let queued: Vec<_> = core::iter::from_fn(|| d.take_launch()).collect();
    assert_eq!(queued, alloc::vec![b"Notes".to_vec(); LAUNCH_MAX]);
    assert!(
        d.history
            .iter()
            .any(|n| n.body.starts_with(b"launches are waiting"))
    );
    // A press outside the open menu closes it, as for the other popups.
    d.key(0x1B, SUPER);
    press(&mut d, (10, 10));
    assert_eq!(d.chrome(), None);
    assert_eq!(d.take_launch(), None);
}
