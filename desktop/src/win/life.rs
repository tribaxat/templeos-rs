//! Creating, titling, closing and removing windows (AD11).
use super::*;

impl Desk {
    /// A new `w` by `h` window of `owner`, on top and focused; its slot. `E_INVAL` for a side
    /// of 0 or over `MAX_SIDE`; `E_LIMIT` when the owner has `PER_OWNER`, the desk
    /// `MAX_WINDOWS`, the pixels would pass `MAX_PIXELS` or the heap has no room.
    pub fn create(&mut self, owner: u32, w: usize, h: usize) -> Result<usize, i64> {
        self.open(owner, w, h, None)
    }

    /// A child frame at a signed offset from the parent's content origin (GUI13).
    pub fn create_child(
        &mut self,
        owner: u32,
        parent: usize,
        kind: u64,
        [x, y, w, h]: [i32; 4],
    ) -> Result<usize, i64> {
        let p = self.window(parent).ok_or(E_INVAL)?;
        if p.owner != owner
            || p.parent.is_some()
            || p.minimised
            || self.child(parent).is_some()
            || !matches!(kind, WS_CHILD | WS_MENU | WS_MODAL)
        {
            return Err(E_INVAL);
        }
        let offset = (BORDER + i64::from(x), TITLE + i64::from(y));
        self.open(owner, w as usize, h as usize, Some((parent, kind, offset)))
    }

    /// The kernel authenticates the fixed panel. Child creation checks
    /// parent ownership and binds protection before returning the handle.
    pub fn credential_modal(
        &mut self,
        owner: u32,
        parent: usize,
        rect: [i32; 4],
    ) -> Result<usize, i64> {
        let slot = self.create_child(owner, parent, WS_MODAL, rect)?;
        self.wins[slot].as_mut().ok_or(E_INVAL)?.private_modal = true;
        self.capture = None;
        Ok(slot)
    }

    pub(super) fn capture_blocked(&self) -> bool {
        self.wins.iter().flatten().any(|w| w.private_modal)
    }

    pub(super) fn open(
        &mut self,
        owner: u32,
        w: usize,
        h: usize,
        child: Option<(usize, u64, (i64, i64))>,
    ) -> Result<usize, i64> {
        if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
            return Err(E_INVAL);
        }
        let owned = self.wins.iter().flatten().filter(|x| x.owner == owner);
        if owned.count() >= PER_OWNER || self.pixels + w * h > MAX_PIXELS {
            return Err(E_LIMIT);
        }
        let slot = self.wins.iter().position(Option::is_none).ok_or(E_LIMIT)?;
        let insert_at = if let Some((parent, ..)) = child {
            self.z.iter().position(|&s| s == parent).ok_or(E_INVAL)? + 1
        } else {
            self.z.len()
        };
        let next = self.next_id.checked_add(1).ok_or(E_LIMIT)?;
        let px = content(w, h)?;
        // Centred above the panel, each next window 24 pixels lower right, eight in a cycle.
        let at = i64::from((self.next_id - 1) % 8) * 24;
        let (ow, oh) = (w as i64 + 2 * BORDER, h as i64 + TITLE + BORDER);
        let (dx, dy) = (self.w - ow, self.h - PANEL - oh);
        let (mut x, mut y) = ((dx / 2 + at).max(8), (dy / 2 + at).max(8));
        if dx >= 0 && dy >= 0 {
            x = x.min(dx);
            y = y.min(dy);
        }
        self.wins[slot] = Some(Window {
            id: self.next_id,
            workspace: self.workspace,
            private_modal: false,
            owner,
            parent: child.map(|c| c.0),
            offset: child.map_or((0, 0), |c| c.2),
            kind: child.map_or(0, |c| c.1),
            x,
            y,
            w,
            h,
            px,
            queue: VecDeque::new(),
            settings_pending: false,
            dropped: 0,
            title: Vec::new(),
            restore: None,
            minimised: false,
            min: (MIN_W, MIN_H),
            text: (0, 0, 0, 0),
            since: 0,
            close_at: None,
            hung: false,
            app: Vec::new(),
            unsaved: false,
        });
        self.next_id = next;
        self.pixels += w * h;
        if let Some((parent, kind, _)) = child {
            // The validated parent is in the stack. Inserting beside it preserves the
            // foreground task, including any switcher preview, for a plain transient.
            self.z.insert(insert_at, slot);
            self.place_child(parent, slot);
            if kind != WS_CHILD && self.active(parent) {
                self.cancel_grab(parent);
                self.set_focus(Some(parent));
            }
        } else {
            self.set_focus(Some(slot));
        }
        if self.active(slot) {
            self.damage_shell();
        }
        Ok(slot)
    }

    /// Sets the title of `slot` (GUI1). `E_INVAL` unless it is 1 to `TITLE_MAX` bytes of
    /// printable ASCII (bytes beyond wait for GUI38) and `slot` holds a window; nothing changes
    /// then.
    pub fn set_title(&mut self, slot: usize, t: &[u8]) -> Result<(), i64> {
        let ok = (1..=TITLE_MAX).contains(&t.len()) && t.iter().all(|c| (0x20..=0x7E).contains(c));
        let win = self.wins.get_mut(slot).and_then(Option::as_mut);
        let win = win.filter(|_| ok).ok_or(E_INVAL)?;
        win.title = t.to_vec();
        self.title_changed(slot);
        Ok(())
    }

    pub(super) fn title_changed(&mut self, slot: usize) {
        if self.active(slot) {
            self.refresh_more();
            self.damage_window(slot);
            self.damage_shell();
        }
    }

    /// Sets the smallest content a resize of `slot` leaves (GUI8); a window already smaller is
    /// not grown, as with the default `MIN_W` by `MIN_H`. `E_INVAL` unless each side is 1 to
    /// `MAX_SIDE` and `slot` holds a window; nothing changes then.
    pub fn set_min(&mut self, slot: usize, w: u64, h: u64) -> Result<(), i64> {
        let side = |v: u64| (1..=MAX_SIDE as u64).contains(&v).then_some(v as usize);
        let win = self.wins.get_mut(slot).and_then(Option::as_mut);
        let (Some(win), Some(w), Some(h)) = (win, side(w), side(h)) else {
            return Err(E_INVAL);
        };
        win.min = (w, h);
        Ok(())
    }

    /// The pointer over `(x, y, w, h)` of the content of `slot` is a text bar (GUI8); an empty
    /// area has none. `E_INVAL` unless each value is at most `MAX_SIDE` and `slot` holds a
    /// window; nothing changes then. The area may reach past the content.
    pub fn set_text_area(&mut self, slot: usize, r: [u64; 4]) -> Result<(), i64> {
        let win = self.wins.get_mut(slot).and_then(Option::as_mut);
        let win = win.filter(|_| r.iter().all(|&v| v <= MAX_SIDE as u64));
        win.ok_or(E_INVAL)?.text = (r[0] as i64, r[1] as i64, r[2] as i64, r[3] as i64);
        Ok(())
    }

    /// Records whether `slot` holds unsaved work (GUI20). `E_INVAL` unless `on` is 0 or 1 and
    /// `slot` holds a window; nothing changes then.
    pub fn set_unsaved(&mut self, slot: usize, on: u64) -> Result<(), i64> {
        let win = self.wins.get_mut(slot).and_then(Option::as_mut);
        win.filter(|_| on <= 1).ok_or(E_INVAL)?.unsaved = on == 1;
        Ok(())
    }

    pub(super) fn active(&self, slot: usize) -> bool {
        self.window(self.root(slot))
            .is_some_and(|w| w.workspace == self.workspace)
    }

    pub(super) fn shown(&self, slot: usize) -> bool {
        self.active(slot) && self.window(slot).is_some_and(|w| !w.minimised)
    }

    /// The topmost window that is not minimised.
    pub(super) fn top(&self) -> Option<usize> {
        self.z.iter().rev().copied().find(|&s| self.shown(s))
    }

    /// Removes the window in `slot`; the focus passes to the top window left.
    pub fn close(&mut self, slot: usize) {
        let active = self.active(slot);
        let old_buttons = self.layout().buttons;
        if active && self.switching.is_some() {
            self.damage_shell();
            if self.switching == Some(slot) {
                self.switching = None;
            }
        }
        if let Some(c) = self.child(slot) {
            self.remove(c);
        }
        self.remove(slot);
        if self.focus.is_some_and(|s| self.window(s).is_none()) {
            self.focus = None;
            self.set_focus(self.top());
        }
        if active {
            self.reconcile_panel(old_buttons, false);
        }
    }

    pub(super) fn remove(&mut self, slot: usize) {
        if self.active(slot) {
            self.damage_shell();
        }
        self.damage_window(slot);
        let Some(win) = self.wins.get_mut(slot).and_then(Option::take) else {
            return;
        };
        self.pixels -= win.w * win.h;
        self.z.retain(|&s| s != slot);
        self.cancel_grab(slot);
        if self.back == Some(slot) {
            self.back = None;
        }
        if self.click.is_some_and(|c| c.0 == slot) {
            self.click = None; // a new window in this slot must not finish a double click
        }
    }

    /// A close or a change in notice width can shift the tasks under More.
    pub(super) fn reconcile_panel(&mut self, old_buttons: usize, first_notice: bool) {
        if let Some(Chrome::Panel(i)) = self.chrome {
            let buttons = self.layout().buttons;
            let i = if self.history.is_empty() {
                i.min(self.agent_index())
            } else if i > old_buttons {
                buttons + (i - old_buttons) + usize::from(first_notice)
            } else {
                i.min(buttons)
            };
            self.chrome = Some(Chrome::Panel(i));
        } else if self.chrome == Some(Chrome::More) {
            // Never dispatch a click to a different window after the list shifts.
            self.set_chrome(None);
        }
    }
}
