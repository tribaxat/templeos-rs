use super::*;
use alloc::vec;

/// A desk with a clock and a notice, as wide as `w`.
fn status_desk(w: usize) -> Desk {
    let mut d = Desk::new(w, 600, 1);
    d.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
    d.set_notice(b"Background");
    d
}

fn press(d: &mut Desk, i: usize, button: u32) {
    let (x, y, ..) = d.element(i).parts();
    d.pointer(x + 4 - d.ptr.0, d.h - PANEL + y + 4 - d.ptr.1, button);
    d.pointer(0, 0, 0);
}

fn labels(d: &Desk) -> Vec<&'static [u8]> {
    INDICATORS.iter().map(|&i| d.status().label(i)).collect()
}

#[test]
fn unknown_until_reported_never_healthy() {
    let d = status_desk(1280);
    assert_eq!(labels(&d), [b"N?", b"U?", b"A?"]);
    assert!(INDICATORS.iter().all(|&i| d.status().alert(i)));
    let tip = d.status().describe(Indicator::Update);
    assert!(tip.starts_with(b"Update: unknown"));
    // Control: a reported healthy state reads as one, dim.
    let mut d = d;
    d.set_status(|s| {
        s.net = Net::Online;
        s.update = Update::Current;
        s.agent_runs(false);
    });
    assert_eq!(labels(&d), [b"N+", b"U+", b"A-"]);
    assert!(INDICATORS.iter().all(|&i| !d.status().alert(i)));
}

#[test]
fn indicators_sit_before_the_clock_at_every_width() {
    for w in (760..=2000).step_by(8) {
        let d = status_desk(w);
        assert_eq!(d.status_count(), INDICATORS.len(), "width {w}");
        let first = d.status_first();
        let alerts = d.element(first - 1).parts();
        let clock = d.element(d.agent_index() - 1).parts();
        let last_ws = d.workspace_button(4).parts();
        let mut left = (alerts.0 + alerts.2).max(last_ws.0 + last_ws.2);
        for k in 0..INDICATORS.len() {
            let (x, _, width, _) = d.element(first + k).parts();
            assert!(x >= left && width > 0, "indicator {k} overlaps at {w}");
            left = x + width;
        }
        assert!(left <= clock.0, "indicators reach the clock at {w}");
        assert_eq!(clock.2, CLOCK_W - 4);
    }
}

#[test]
fn narrow_desk_drops_the_area_and_keeps_its_tasks() {
    // 640 wide, or a live session below 760: no room for a task and More beside it.
    for (w, live) in [(640, false), (736, true)] {
        let mut d = Desk::new(w, 480, 1);
        d.set_live_session(live);
        let before = d.layout();
        d.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
        assert_eq!((d.status_room(), d.status_count()), (0, 0));
        assert_eq!(d.indicator(d.status_first()), None);
        assert_eq!(d.layout().buttons, before.buttons.min(d.layout().buttons));
        // The clock and Agent keep their places and actions.
        d.activate(d.agent_index() - 1);
        assert_eq!(d.chrome(), Some(Chrome::Calendar));
    }
    // The control: from the threshold up, all three show.
    let at = (476 + 2 * TASK_MIN + STATUS_W) as usize;
    assert_eq!(Desk::new(at - 1, 480, 1).status_count(), 0);
    assert_eq!(Desk::new(at, 480, 1).status_count(), INDICATORS.len());
}

#[test]
fn each_indicator_opens_settings_by_pointer_and_keys() {
    for k in 0..INDICATORS.len() {
        let mut d = status_desk(1280);
        let i = d.status_first() + k;
        press(&mut d, i, 1);
        assert_eq!(d.take_launch().as_deref(), Some(SETTINGS), "click {k}");
        assert_eq!(d.chrome(), None);
        // The keyboard: the panel's element, then Enter.
        d.set_chrome(Some(Chrome::Panel(i)));
        d.key(10, 0);
        assert_eq!(d.take_launch().as_deref(), Some(SETTINGS), "key {k}");
        // The right button opens nothing.
        press(&mut d, i, 2);
        assert_eq!(d.take_launch(), None);
    }
    // The control: the clock next to them still opens the month.
    let mut d = status_desk(1280);
    let clock = d.agent_index() - 1;
    press(&mut d, clock, 1);
    assert_eq!(
        (d.chrome(), d.take_launch()),
        (Some(Chrome::Calendar), None)
    );
}

#[test]
fn a_state_change_repaints_once() {
    let mut d = status_desk(1280);
    d.damage = None;
    d.set_status(|s| s.net = Net::Unknown);
    assert_eq!(d.damage, None, "an unchanged state repaints");
    // Rapid changes: each repaints the panel, the last one shows.
    for net in [Net::Starting, Net::Online, Net::Off, Net::Starting] {
        d.damage = None;
        d.set_status(|s| s.net = net);
        let (_, y0, _, y1) = d.damage.unwrap();
        assert!(y0 <= d.h - PANEL && y1 >= d.h);
    }
    assert_eq!(d.status().label(Indicator::Net), b"N~");
    d.set_status(|s| s.update = Update::Unconfirmed);
    assert_eq!(d.status().label(Indicator::Update), b"U!");
    d.set_status(|s| s.update = Update::Pending);
    assert_eq!(d.status().label(Indicator::Update), b"U~");
}

#[test]
fn agent_fault_stays_until_an_agent_runs() {
    let mut s = Status::default();
    s.agent_runs(true);
    assert_eq!(s.agent, Agent::Running);
    s.agent = Agent::Failed;
    s.agent_runs(false);
    assert_eq!(s.agent, Agent::Failed, "a stopped agent hid its fault");
    s.agent_runs(true);
    assert_eq!(s.agent, Agent::Running);
    s.agent_runs(false);
    assert_eq!(s.agent, Agent::Off);
}

#[test]
fn no_volume_indicator_without_gui42() {
    assert_eq!(
        INDICATORS,
        [Indicator::Net, Indicator::Update, Indicator::Agent]
    );
    let s = Status::default();
    for i in INDICATORS {
        assert!(!s.describe(i).starts_with(b"Volume"));
    }
}

#[test]
fn tip_names_the_state_in_words() {
    let mut d = status_desk(1280);
    d.set_status(|s| s.net = Net::Online);
    let first = d.status_first();
    let (x, ..) = d.element(first).parts();
    d.pointer(x + 4 - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 0);
    let (_, label) = d.tip().unwrap();
    assert_eq!(label, b"Network: online. Opens Settings");
    // The keyboard focus shows the same tip.
    d.set_chrome(Some(Chrome::Panel(first + 2)));
    assert_eq!(d.tip().unwrap().1, b"Agent: unknown. Opens Settings");
    // The control: the clock has no tip.
    d.set_chrome(Some(Chrome::Panel(d.agent_index() - 1)));
    assert_eq!(d.tip(), None);
}

#[test]
fn drawn_at_both_scales() {
    for k in [1, 2] {
        let (w, h) = (1280 * k, 600 * k);
        let mut d = Desk::new(w, h, k);
        assert_eq!(d.status_count(), INDICATORS.len());
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        d.compose(&mut s).unwrap();
        let unknown = s.hash();
        for k2 in 0..INDICATORS.len() {
            let (x, y, width, height) = d.indicator_rect(k2).parts();
            let top = (d.h - PANEL + y) as usize * k;
            let cells = (x as usize * k..(x + width) as usize * k)
                .flat_map(|cx| (top..top + height as usize * k).map(move |cy| (cx, cy)));
            let colours: Vec<u32> = cells.map(|(cx, cy)| s.get(cx, cy)).collect();
            assert!(
                colours.iter().any(|&c| c != colours[0]),
                "blank indicator {k2} at {k}"
            );
        }
        d.set_status(|s| s.net = Net::Online);
        d.compose(&mut s).unwrap();
        assert_ne!(s.hash(), unknown, "the change was not drawn at scale {k}");
    }
}
