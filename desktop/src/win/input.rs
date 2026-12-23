//! Window content, keyboard input, event queues, focus, placement and snapping (AD11).
use super::*;

impl Desk {
    /// Copies `src`, `w` by `h` pixels of `0xRRGGBB` line by line, into the content of `slot`
    /// at `(x, y)`. `E_INVAL` when the rectangle is not inside the content or `src` does not
    /// hold exactly its pixels; nothing changes then.
    pub fn draw(
        &mut self,
        slot: usize,
        (x, y, w, h): (usize, usize, usize, usize),
        src: &[u32],
    ) -> Result<(), i64> {
        let win = self
            .wins
            .get_mut(slot)
            .and_then(Option::as_mut)
            .ok_or(E_INVAL)?;
        let fits = |p: usize, n: usize, max: usize| p.checked_add(n).is_some_and(|e| e <= max);
        if !fits(x, w, win.w) || !fits(y, h, win.h) || w.checked_mul(h) != Some(src.len()) {
            return Err(E_INVAL);
        }
        if w > 0 {
            for (r, line) in src.chunks_exact(w).enumerate() {
                win.px[(y + r) * win.w + x..][..w].copy_from_slice(line);
            }
        }
        let (cx, cy) = (win.x + BORDER, win.y + TITLE);
        if self.shown(slot) {
            self.damage((cx + x as i64, cy + y as i64, w as i64, h as i64));
        }
        Ok(())
    }

    /// The settings' keyboard layout and pointer speed (GUI37). An unchanged speed keeps the
    /// remainders it carries.
    pub fn set_input(&mut self, layout: Layout, pointer_percent: u16) {
        self.ps2.set_layout(layout);
        self.usb.set_layout(layout);
        if self.speed.percent != i64::from(pointer_percent) {
            self.speed = Speed::new(pointer_percent);
        }
    }

    /// One coalesced wakeup per window, independent of the input queue's
    /// reservations for button releases, focus, resize and close. The whole desk repaints, in
    /// case the theme changed (GUI33).
    /// The global keys as the settings set them (GUI55); the next key press uses them.
    pub fn set_keys(&mut self, keys: &Bindings) {
        self.keys = keys.clone();
        self.keys_top = self.keys_top.min(KEY_ROWS - self.key_rows());
        self.damage_shell();
    }

    /// Rows of the key list that fit above the panel, at least one.
    pub(super) fn key_rows(&self) -> usize {
        let room = (self.h - PANEL - HEADER - 6) / LINE;
        (room.max(1) as usize).min(KEY_ROWS)
    }

    pub fn settings_changed(&mut self) {
        for w in self.wins.iter_mut().flatten() {
            w.settings_pending = true;
        }
        self.damage((0, 0, self.w, self.h));
    }

    /// The next event of `slot`'s queue.
    pub fn event(&mut self, slot: usize) -> Option<Event> {
        let win = self.wins.get_mut(slot)?.as_mut()?;
        if core::mem::take(&mut win.settings_pending) {
            return Some(Event::Settings);
        }
        win.since = self.now; // the application reads: the next event has waited no longer
        let e = win.queue.pop_front().map(|(event, _)| event);
        if e == Some(Event::Close) {
            win.close_at = None;
            self.age();
        }
        e
    }

    /// Whether a wait on `slot` ends (`handle_wait`, GUI11): an event is queued, or the slot
    /// holds no window, so the waiter learns of it from `event` instead of sleeping for good.
    pub fn pending(&self, slot: usize) -> bool {
        self.wins
            .get(slot)
            .and_then(Option::as_ref)
            .is_none_or(|w| w.settings_pending || !w.queue.is_empty())
    }

    pub(super) fn send(&mut self, slot: usize, e: Event) {
        self.enqueue(slot, e, QueueKind::Other);
    }

    pub(super) fn enqueue(&mut self, slot: usize, e: Event, kind: QueueKind) -> bool {
        if let Some(w) = self.wins.get_mut(slot).and_then(Option::as_mut) {
            if w.queue.is_empty() {
                w.since = self.now;
            }
            if e == Event::Close {
                w.close_at.get_or_insert(self.now); // a repeated request replaces, not restarts
            }
            return w.push(e, kind);
        }
        false
    }

    pub(super) fn raise(&mut self, slot: usize) {
        self.z.retain(|&s| s != slot);
        self.z.push(slot);
        self.damage_window(slot);
    }

    /// Raises `slot`, restoring it when minimised, and gives it the focus, which a shell element
    /// then loses; each side of a change gets a focus event.
    pub(super) fn set_focus(&mut self, slot: Option<usize>) {
        self.dismiss_switcher();
        let slot = slot.map(|s| self.target(s));
        if let Some(s) = slot {
            let root = self.root(s);
            for member in [Some(root), self.child(root)].into_iter().flatten() {
                if let Some(win) = self.wins[member].as_mut().filter(|w| w.minimised) {
                    win.minimised = false;
                    self.damage_shell();
                }
                self.raise(member);
            }
            if self.chrome.is_some() {
                self.damage_shell();
                (self.chrome, self.back) = (None, None);
            }
        }
        if self.focus == slot {
            return;
        }
        if matches!(self.capture, Some(Capture::Window(_))) {
            self.capture = None;
        }
        self.damage_shell();
        if let Some(old) = self.focus {
            self.send(old, Event::Focus(false));
            self.damage_window(old);
        }
        if let Some(s) = slot {
            self.send(s, Event::Focus(true));
            // Taking the focus answers a request for attention (GUI56).
            let root = self.window(self.root(s)).map(|w| w.id);
            self.attention.retain(|&id| Some(id) != root);
        }
        self.focus = slot;
        self.engaged = false;
    }

    /// Whether the window with the focus has had a key or a button press from the user since
    /// it took the focus: the clipboard's condition, so opening a window, which takes the
    /// focus by itself, does not open the clipboard.
    pub fn engaged(&self) -> bool {
        self.focus.is_some() && self.engaged
    }

    /// Moves the frame of `slot` to `(x, y)`, kept where its title bar can still be grabbed,
    /// above the panel.
    pub(super) fn move_to(&mut self, slot: usize, x: i64, y: i64) {
        if let Some(p) = self.window(slot).and_then(|w| self.window(w.parent?)) {
            let (px, py) = (p.x, p.y);
            if let Some(w) = &mut self.wins[slot] {
                // A grab reports the visible, possibly clamped position on untouched axes.
                if x != w.x {
                    w.offset.0 = x - px;
                }
                if y != w.y {
                    w.offset.1 = y - py;
                }
            }
        }
        self.place(slot, x, y);
        if let Some(c) = self.child(slot) {
            self.place_child(slot, c);
        }
    }

    pub(super) fn place_child(&mut self, parent: usize, child: usize) {
        if let (Some(p), Some(w)) = (self.window(parent), self.window(child)) {
            self.place(child, p.x + w.offset.0, p.y + w.offset.1);
        }
    }

    pub(super) fn place(&mut self, slot: usize, x: i64, y: i64) {
        let (sw, sh) = (self.w, self.h);
        self.damage_window(slot);
        if let Some(win) = self.wins[slot].as_mut() {
            let (_, _, w, h) = win.outer();
            if win.kind == WS_MENU {
                // Keep the rows accessible. Prefer the complete frame, then the
                // content if only the decorations would exceed the work area.
                let work = sh - PANEL;
                let left = (sw - w).clamp(-BORDER, 0);
                let top = (work - h).clamp(-TITLE, 0);
                win.x = x.clamp(left, (sw - w).max(left));
                win.y = y.clamp(top, (work - h).max(top));
            } else {
                let lo = 24 - w;
                win.x = x.clamp(lo, (sw - 24).max(lo));
                win.y = y.clamp(0, (sh - PANEL - TITLE).max(0));
            }
        }
        self.damage_window(slot);
    }

    /// Resizes the content of `slot`, clamped to `MAX_SIDE` and to the window's minimum, `MIN_W`
    /// by `MIN_H` unless its application set one (or the current side, if smaller, so a shrink
    /// never grows a small window); the content is kept from the top left. A size past the
    /// pixel bound, or one the heap has no room for, is refused and nothing changes. Whether the
    /// content has the clamped size now.
    pub(super) fn resize(&mut self, slot: usize, w: i64, h: i64) -> bool {
        let Some(win) = self.wins[slot].as_ref() else {
            return false;
        };
        let w = w.clamp(win.min.0.min(win.w) as i64, MAX_SIDE as i64) as usize;
        let h = h.clamp(win.min.1.min(win.h) as i64, MAX_SIDE as i64) as usize;
        self.set_size(slot, w, h)
    }

    /// `resize` without the clamp, for a size the window had before (a restore).
    /// A restore therefore ignores a minimum that `set_min` raised meanwhile: the window gets
    /// back its own size, even below that minimum (#510).
    pub(super) fn set_size(&mut self, slot: usize, w: usize, h: usize) -> bool {
        let Some(win) = self.wins[slot].as_ref() else {
            return false;
        };
        let (ow, oh) = (win.w, win.h);
        let menu_parent = win.parent.filter(|_| win.kind == WS_MENU);
        if (w, h) == (ow, oh) {
            return true;
        }
        if self.pixels - ow * oh + w * h > MAX_PIXELS {
            return false;
        }
        let Ok(mut px) = content(w, h) else {
            return false;
        };
        let (cw, ch) = (w.min(ow), h.min(oh));
        for r in 0..ch {
            px[r * w..][..cw].copy_from_slice(&win.px[r * ow..][..cw]);
        }
        self.damage_window(slot);
        if let Some(win) = self.wins[slot].as_mut() {
            (win.w, win.h, win.px) = (w, h, px);
        }
        self.pixels = self.pixels - ow * oh + w * h;
        if let Some(parent) = menu_parent {
            self.place_child(parent, slot);
        } else {
            self.damage_window(slot);
        }
        self.send(
            slot,
            Event::Resize {
                w: w as u32,
                h: h as u32,
            },
        );
        true
    }

    /// A resize by the pointer (GUI8): `edges` of `slot`'s frame, pressed at `at` with the frame
    /// at `(x, y)` and the content `w` by `h`, follow the pointer. The opposite edges stay
    /// where they were, also when the size is clamped; the top edge stops at the screen's top.
    /// shortcut: a shrink that would push the title bar off the screen's right or bottom is
    /// held there by `move_to`, so the opposite edge moves; bound the shrink if that matters.
    pub(super) fn drag_edges(
        &mut self,
        slot: usize,
        edges: u8,
        at: (i64, i64),
        (x, y, w, h): (i64, i64, i64, i64),
    ) {
        let (dx, dy) = (self.ptr.0 - at.0, self.ptr.1 - at.1);
        let dw = if edges & LEFT != 0 {
            -dx
        } else {
            dx * i64::from(edges & RIGHT != 0)
        };
        let dh = if edges & TOP != 0 {
            (-dy).min(y.max(0))
        } else {
            dy * i64::from(edges & BOTTOM != 0)
        };
        let resized = self.resize(slot, w + dw, h + dh);
        let Some(win) = self.window(slot) else { return };
        let (nw, nh) = (win.w as i64, win.h as i64);
        let menu = win.kind == WS_MENU;
        // Use the grab frame even if set_size restored the menu's parent anchor.
        let (ox, oy) = if menu { (x, y) } else { (win.x, win.y) };
        let nx = if edges & LEFT != 0 { x + w - nw } else { ox };
        let ny = if edges & TOP != 0 { y + h - nh } else { oy };
        if menu {
            // Clamp without rewriting the offset used by keyboard resize.
            if resized && (nx, ny) != (win.x, win.y) {
                self.place(slot, nx, ny);
            }
        } else if edges & (LEFT | TOP) != 0 {
            self.move_to(slot, nx, ny);
        }
    }

    /// Where the pointer's shape is drawn around `(x, y)`.
    pub(super) fn damage_pointer(&mut self, (x, y): (i64, i64)) {
        self.damage((x - POINTER, y - POINTER, 3 * POINTER, 3 * POINTER));
    }

    /// The pointer's shape (GUI8): during a resize the shape of its edges; else over a frame's
    /// edge that edge's, over a window whose application has left an event unread for `BUSY_MS`
    /// the busy mark, over a content's text area the text bar, and the arrow elsewhere, also
    /// during a move and over the panel.
    pub fn cursor(&self) -> Cursor {
        let slot = match self.grab {
            Some(Grab::Resize { edges, .. }) => return Cursor::of(edges),
            Some(Grab::Move { .. }) => return Cursor::Arrow,
            Some(Grab::Content(s)) => Some(s),
            None if self.swallow => return Cursor::Arrow,
            None => self.hit(),
        };
        let Some(win) = slot.and_then(|s| self.window(s)) else {
            return Cursor::Arrow;
        };
        let edges = win.edges(self.ptr);
        if edges != 0 && self.grab.is_none() {
            Cursor::of(edges)
        } else if !win.queue.is_empty() && self.now.saturating_sub(win.since) >= BUSY_MS {
            Cursor::Busy
        } else if win.in_text(win.local(self.ptr)) {
            Cursor::Text
        } else {
            Cursor::Arrow
        }
    }

    /// Split the outer frame, giving odd pixels to the right and bottom.
    pub(super) fn side(&self, right: bool) -> (i64, i64, i64, i64) {
        let mid = self.w / 2;
        if right {
            (mid, 0, self.w - mid, self.h - PANEL)
        } else {
            (0, 0, mid, self.h - PANEL)
        }
    }

    pub(super) fn snap_preview(&self) -> Option<(i64, i64, i64, i64)> {
        let Grab::Move {
            slot, moved: true, ..
        } = self.grab?
        else {
            return None;
        };
        let win = self.window(slot)?;
        if win.restore.is_some() {
            return None;
        }
        let (x, y) = self.ptr;
        let work = self.h - PANEL;
        let frame = if x == 0 || x == self.w - 1 {
            let (left, _, width, _) = self.side(x != 0);
            if y == 0 {
                (left, 0, width, work / 2)
            } else if y >= work - 1 {
                (left, work / 2, width, work - work / 2)
            } else {
                (left, 0, width, work)
            }
        } else if y == 0 {
            (0, 0, self.w, work)
        } else {
            return None;
        };
        self.snap_size(slot, frame).map(|_| frame)
    }

    // A clamped resize would disagree with the outline.
    pub(super) fn snap_size(
        &self,
        slot: usize,
        (_, _, w, h): (i64, i64, i64, i64),
    ) -> Option<(usize, usize)> {
        let win = self.window(slot)?;
        let (w, h) = ((w - 2 * BORDER) as usize, (h - TITLE - BORDER) as usize);
        (win.parent.is_none()
            && (win.min.0.min(win.w)..=MAX_SIDE).contains(&w)
            && (win.min.1.min(win.h)..=MAX_SIDE).contains(&h)
            && self.pixels - win.w * win.h + w * h <= MAX_PIXELS)
            .then_some((w, h))
    }

    pub(super) fn snap(&mut self, slot: usize, frame: (i64, i64, i64, i64)) {
        let Some((w, h)) = self.snap_size(slot, frame) else {
            return;
        };
        let Some(win) = self.window(slot) else { return };
        let mut saved = win.save_geometry(frame.2 == self.w);
        if let Some(Grab::Move { origin, .. }) = self.grab {
            (saved.x, saved.y) = origin;
        }
        if self.set_size(slot, w, h) {
            self.move_to(slot, frame.0, frame.1);
            if let Some(win) = &mut self.wins[slot] {
                win.restore = Some(saved);
            }
        }
    }

    /// Maximises `slot` to fill the area above the panel, keeping its geometry, or restores
    /// that geometry when it is maximised (GUI5), also a size under the minimum. A size the
    /// pixel bound or the heap refuses changes nothing.
    pub(super) fn toggle_max(&mut self, slot: usize) {
        let Some(win) = self.window(slot) else { return };
        let (keep, (x, y, w, h)) = match win.restore.filter(|r| r.maximised) {
            Some(r) => (None, (r.x, r.y, r.w as i64, r.h as i64)),
            None => {
                let full = (self.w - 2 * BORDER, self.h - PANEL - TITLE - BORDER);
                (Some(win.save_geometry(true)), (0, 0, full.0, full.1))
            }
        };
        let done = if keep.is_some() {
            self.resize(slot, w, h)
        } else {
            self.set_size(slot, w as usize, h as usize)
        };
        if done {
            self.move_to(slot, x, y);
            if let Some(win) = self.wins[slot].as_mut() {
                win.restore = keep;
            }
            self.damage_window(slot);
        }
    }

    pub(super) fn end_grab(&mut self) {
        if self.grab.take().is_some() && self.ptr.1 >= self.h - PANEL {
            self.damage_tip();
        }
    }

    pub(super) fn cancel_grab(&mut self, slot: usize) {
        if self.grab.is_some_and(|g| grab_slot(g) == slot) {
            // Release before hiding. A closed slot has already lost its event queue.
            if self.grab == Some(Grab::Content(slot)) {
                self.pointer_event(slot, 0, QueueKind::Release);
                self.owned_buttons = 0;
            }
            self.end_grab();
            self.swallow = true;
        }
    }

    /// Hides `slot` with its content and place kept (GUI6): it is not composed and takes no
    /// input, a grab of it ends, and its focus passes to the topmost window still shown.
    pub(super) fn minimise(&mut self, slot: usize) {
        let slot = self.root(slot);
        for member in [Some(slot), self.child(slot)].into_iter().flatten() {
            self.cancel_grab(member);
            if let Some(win) = self.wins[member].as_mut() {
                win.minimised = true;
            }
            self.damage_window(member);
        }
        self.damage_shell();
        if self.focus.map(|s| self.root(s)) == Some(slot) {
            self.set_focus(self.top());
        }
    }

    /// A key byte from the controller.
    pub fn scan(&mut self, b: u8) {
        self.scan_from(None, b);
    }

    /// USB owns its prefix and both sides of each modifier, even with an i8042 present.
    #[cfg(test)]
    pub(super) fn usb_scan(&mut self, b: u8) {
        self.usb_scan_from(0, b);
    }

    pub fn usb_scan_from(&mut self, source: u64, b: u8) {
        self.scan_from(Some(source), b);
    }

    /// The modifiers USB keyboards hold, for the kernel's log.
    pub fn usb_mods(&self) -> u32 {
        self.usb.mods()
    }

    /// Cancel before any synthetic Alt release. `breaks` releases what the keyboard held.
    pub fn usb_detach(&mut self, source: u64, breaks: &[u8]) {
        self.dismiss_switcher();
        if self.usb_accent_source == source {
            self.usb.dead = None;
        }
        breaks.iter().for_each(|&b| self.usb_scan_from(source, b));
        self.workspace_presses.retain(|k| k.0 != Some(source));
    }

    pub(super) fn scan_from(&mut self, source: Option<u64>, b: u8) {
        let (decoder, other, owners) = if source.is_some() {
            (&mut self.usb, self.ps2.held, Some(&mut self.usb_owners))
        } else {
            (&mut self.ps2, self.usb.held, None)
        };
        let extended = decoder.e0;
        let physical = (source, extended, b & 0x7f);
        // Consume the prefix, but never feed a held workspace key to the layout:
        // a repeat after modifier release could take another keyboard's dead accent.
        if b & 0x80 == 0 && self.workspace_presses.contains(&physical) {
            decoder.e0 = false;
            return;
        }
        let pending = decoder.dead.is_some();
        let presses = decoder.scan_with(b, other, owners);
        if let Some(pipe) = source
            && !pending
            && decoder.dead.is_some()
        {
            self.usb_accent_source = pipe;
        }
        if b == 0xE0 {
            return;
        }
        if b == 0xFF {
            self.workspace_presses.retain(|k| k.0 != source);
            self.dismiss_switcher();
            return;
        }
        if b & 0x80 != 0 {
            self.workspace_presses.retain(|k| *k != physical);
            if b == 0xB8
                && (self.ps2.mods() | self.usb.mods()) & ALT == 0
                && let Some(slot) = self.switching
            {
                self.set_focus(Some(slot));
            }
            return;
        }
        if let Some((code, mods)) = presses[0] {
            self.key(code, mods);
        }
        // A saved glyph binding wins. Only workspace actions may alias a shifted
        // number-row key, including a layout with no ASCII glyph (UK Shift+3).
        let exact = presses[1].and_then(|(code, mods)| self.keys.action(mods, code));
        let alias = !extended
            && (2..=5).contains(&b)
            && (self.ps2.mods() | self.usb.mods()) == SUPER | SHIFT;
        let row = exact.or_else(|| {
            if alias {
                self.keys.action(SUPER | SHIFT, u32::from(b'1' + b - 2))
            } else {
                None
            }
        });
        if let Some(i) =
            row.filter(|&i| matches!(GLOBAL_KEYS[i].2, Act::Workspace(_) | Act::SendTo(_)))
        {
            self.workspace_presses.push(physical);
            // The switcher owns Escape even when it is a workspace binding.
            let (mods, code) = self.keys.key(i);
            self.key(code, mods);
        } else if let Some((code, mods)) = presses[1] {
            self.key(code, mods);
        }
    }

    pub(super) fn dismiss_switcher(&mut self) {
        if self.switching.is_some() {
            self.damage_shell();
            self.switching = None;
            self.damage_shell();
        }
    }

    /// The switcher consumes all presses while open. Otherwise route global keys first.
    pub fn key(&mut self, code: u32, mods: u32) {
        let action = self.keys.action(mods, code).map(|row| GLOBAL_KEYS[row].2);
        if self.switching.is_some() && !matches!(action, Some(Act::NextWindow | Act::PrevWindow)) {
            if code == 0x1B {
                self.dismiss_switcher();
            }
            return;
        }
        if let Some(act) = action {
            return self.act(act);
        }
        if code == K_PRINT {
            return;
        }
        if let Some(c) = self.chrome {
            return self.chrome_key(c, code, mods);
        }
        if let Some(f) = self.focus {
            self.engaged = true;
            self.send(f, Event::Key { code, mods });
        }
    }

    pub(super) fn change_workspace(&mut self, n: u8, moving: bool) {
        if !(1..=4).contains(&n) || n == self.workspace {
            return;
        }
        let moving_root = if moving {
            let Some(s) = self.focus else { return };
            Some(self.root(s))
        } else {
            None
        };
        self.click = None;
        if let Some(grab) = self.grab {
            self.cancel_grab(grab_slot(grab));
        }
        let next = if let Some(root) = moving_root {
            if let Some(w) = self.wins[root].as_mut() {
                w.workspace = n;
            }
            self.top()
        } else {
            self.last_focus[usize::from(self.workspace - 1)] = self
                .focus
                .or(self.back)
                .and_then(|s| self.window(s))
                .map(|w| w.id);
            self.workspace = n;
            self.last_focus[usize::from(n - 1)]
                .and_then(|id| self.slot(id))
                .filter(|&s| self.shown(s))
                .or_else(|| self.top())
        };
        if self.chrome.is_some() {
            self.back = next;
            self.set_chrome(None);
        } else {
            self.set_focus(next);
        }
        self.damage((0, 0, self.w, self.h));
    }

    pub(super) fn act(&mut self, act: Act) {
        match act {
            Act::Screenshot | Act::WindowShot if self.capture_blocked() => {}
            Act::Workspace(n) => self.change_workspace(n, false),
            Act::SendTo(n) => self.change_workspace(n, true),
            Act::Screenshot => {
                self.capture.get_or_insert(Capture::Screen);
            }
            Act::WindowShot => {
                if let Some(w) = self.focus.and_then(|slot| self.window(slot)) {
                    let id = w.id;
                    self.capture.get_or_insert(Capture::Window(id));
                }
            }
            Act::Launcher if self.chrome == Some(Chrome::Launcher) => self.set_chrome(None),
            Act::Launcher => self.set_chrome(Some(Chrome::Launcher)),
            Act::Keys if self.chrome == Some(Chrome::Keys) => self.set_chrome(None),
            Act::Keys => self.set_chrome(Some(Chrome::Keys)),
            Act::Power => self.toggle_power(),
            Act::TaskManager => {
                if !self.queue_launch(TASKS.to_vec()) {
                    self.set_notice(b"launches are waiting");
                }
                self.set_chrome(None);
            }
            Act::Open(app) => {
                if !self.queue_launch(app.to_vec()) {
                    self.set_notice(b"launches are waiting");
                }
                self.set_chrome(None);
            }
            Act::Agent => {
                self.set_chrome(None);
                self.activate(self.agent_index());
            }
            Act::Panel => self.set_chrome(Some(Chrome::Panel(0))),
            Act::NextWindow | Act::PrevWindow => {
                let n = self.mru().count();
                if n == 0 {
                    return;
                }
                let current = self
                    .switching
                    .or(self.focus)
                    .or(self.back)
                    .map(|s| self.root(s));
                let at = self.mru().position(|s| Some(s) == current);
                let next = if act == Act::NextWindow {
                    at.map_or(0, |i| (i + 1) % n)
                } else {
                    (at.unwrap_or(0) + n - 1) % n
                };
                self.damage_shell();
                let selected = self.mru().nth(next);
                self.switching = selected;
                self.damage_shell();
            }
            Act::Close => {
                if let Some(f) = self.focus {
                    self.request_close(f);
                }
            }
            Act::Maximise => {
                if let Some(f) = self.focus
                    && !matches!(self.grab, Some(Grab::Move { .. } | Grab::Resize { .. }))
                {
                    self.toggle_max(f);
                }
            }
            Act::SnapLeft | Act::SnapRight => {
                if let Some(f) = self.focus
                    && self.grab.is_none()
                {
                    self.snap(f, self.side(act == Act::SnapRight));
                }
            }
            Act::Minimise => {
                if let Some(f) = self.focus {
                    self.minimise(f);
                }
            }
            Act::Move(dx, dy) | Act::Grow(dx, dy) => {
                let Some(f) = self.focus else { return };
                let Some(win) = self.window(f) else { return };
                let (x, y, w, h) = (win.x, win.y, win.w as i64, win.h as i64);
                if let Act::Grow(..) = act {
                    self.resize(f, w + dx, h + dy);
                } else {
                    self.move_to(f, x + dx, y + dy);
                }
            }
        }
    }
}
