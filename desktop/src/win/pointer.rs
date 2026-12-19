//! The pointer, mouse buttons, wheel and capture (AD11).
use super::*;

impl Desk {
    /// The topmost window whose frame holds the pointer, unless the panel or an open launcher
    /// or agent area covers it.
    pub(super) fn frame_at_pointer(&self) -> Option<usize> {
        let (px, py) = self.ptr;
        let popup = self
            .popup()
            .is_some_and(|(x, y, w, h)| Rect::new(x, y, w, h).contains(px, py));
        if py >= self.h - PANEL || popup {
            return None;
        }
        self.z.iter().rev().copied().find(|&s| {
            self.window(s)
                .is_some_and(|w| self.shown(s) && w.contains(self.ptr))
        })
    }

    /// A modal blocks the parent's hover feedback, motion and wheel as well as its presses.
    pub(super) fn hit(&self) -> Option<usize> {
        self.frame_at_pointer().filter(|&s| self.target(s) == s)
    }

    /// The window and its title-bar button under the pointer: the close button is drawn red,
    /// the others lighter (#432); none during a grab.
    pub(super) fn hot(&self) -> Option<(usize, (i64, i64, i64, i64))> {
        if self.grab.is_some() {
            return None;
        }
        let s = self.hit()?;
        let win = self.window(s)?;
        let (px, py) = self.ptr;
        let on = |b: Option<(i64, i64, i64, i64)>| {
            b.filter(|&(x, y, w, h)| Rect::new(x, y, w, h).contains(px, py))
        };
        let b = on(win.close_box())
            .or(on(win.max_box()))
            .or(on(win.min_box()))?;
        Some((s, b))
    }

    /// The pointer in the content coordinates of the window in `slot`, as an event carries it.
    pub(super) fn local_ptr(&self, slot: usize) -> Option<(i32, i32)> {
        let (x, y) = self.window(slot)?.local(self.ptr);
        let clamp = |v: i64| v.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        Some((clamp(x), clamp(y)))
    }

    pub(super) fn pointer_event(&mut self, slot: usize, buttons: u32, kind: QueueKind) -> bool {
        let Some((x, y)) = self.local_ptr(slot) else {
            return false;
        };
        self.enqueue(slot, Event::Pointer { x, y, buttons }, kind)
    }

    /// Only the report that dismisses the preview loses its accompanying wheel steps.
    pub fn mouse_report(&mut self, dx: i64, dy: i64, buttons: u32, dz: i32) {
        self.mouse_report_from(None, dx, dy, buttons, dz);
    }

    pub(super) fn pointer_buttons(&mut self, source: PointerSource, buttons: u32) -> Option<u32> {
        let foreign =
            matches!(self.grab, Some(Grab::Move { source: owner, .. }) if owner != source);
        let (physical, routed) =
            self.mice
                .iter()
                .position(|m| m.source == source)
                .map_or((0, 0), |i| {
                    let old = self.mice.swap_remove(i);
                    (old.physical, old.routed)
                });
        // A press on wallpaper owns no grab. Another mouse may start a drag
        // there or elsewhere, but the original hold must never become a press.
        if self.grab.is_none() && !self.swallow && self.dismissed == 0 {
            for m in &mut self.mice {
                m.routed = 0;
            }
            self.buttons &= routed;
        }
        let others = self.mice.iter().fold(0, |bits, m| bits | m.routed);
        let fresh = if foreign {
            0
        } else {
            buttons & !physical & !others
        };
        let routed = (routed & buttons) | fresh;
        if buttons != 0 {
            if self.mice.len() == POINTER_SOURCES {
                return None;
            }
            self.mice.push(MouseButtons {
                source,
                physical: buttons,
                routed,
            });
        }
        (!foreign).then_some(others | routed)
    }

    /// PS/2 uses None. USB identifies one endpoint of one device generation.
    pub fn mouse_report_from(
        &mut self,
        source: PointerSource,
        dx: i64,
        dy: i64,
        buttons: u32,
        dz: i32,
    ) {
        let Some(buttons) = self.pointer_buttons(source, buttons) else {
            return;
        };
        let preview = self.switching.is_some();
        let (dx, dy) = self.speed.scale(dx, dy);
        self.pointer_from(source, dx, dy, buttons);
        if !preview {
            self.wheel(dz);
        }
    }

    /// A lost mouse cannot confirm a snap. Content still receives its button release.
    pub fn usb_mouse_detach(&mut self, source: (u64, u8)) {
        if let Some(Grab::Move {
            slot,
            source: owner,
            ..
        }) = self.grab
            && owner == Some(source)
        {
            self.click = None;
            self.cancel_grab(slot);
        }
        self.mouse_report_from(Some(source), 0, 0, 0, 0);
    }

    /// Pointer motion by `(dx, dy)` logical pixels (y grows downwards) with `buttons` held.
    /// A left press on a frame raises and focuses its window and grabs the title bar (move),
    /// an edge (resize: every border, the title bar's top `BORDER` rows and the corner zones,
    /// `Window::edges`). A content press owns the grab through the last release. Buttons
    /// that dismiss a menu or the switcher never reach the grab owner.
    /// Without a grab the window whose content is under the pointer gets the events.
    pub fn pointer(&mut self, dx: i64, dy: i64, buttons: u32) {
        if let Some(buttons) = self.pointer_buttons(None, buttons) {
            self.pointer_from(None, dx, dy, buttons);
        }
    }

    pub(super) fn pointer_from(&mut self, source: PointerSource, dx: i64, dy: i64, buttons: u32) {
        let old = self.ptr;
        self.ptr = (
            old.0.saturating_add(dx).clamp(0, (self.w - 1).max(0)),
            old.1.saturating_add(dy).clamp(0, (self.h - 1).max(0)),
        );
        if self.ptr != old {
            self.damage_pointer(old);
            self.damage_pointer(self.ptr);
            // Over the panel, or just leaving it, the tip may appear, change or go.
            if old.1.max(self.ptr.1) >= self.h - PANEL {
                self.damage_tip();
            }
        }
        let masked = self.dismissed;
        self.dismissed &= buttons;
        let pressed = buttons & !self.buttons & !self.dismissed;
        if pressed != 0 && self.switching.is_some() {
            self.dismiss_switcher();
            self.dismissed |= pressed;
        } else if pressed != 0 && !self.swallow {
            let menu = self.z.iter().rev().copied().find(|&s| {
                self.window(s)
                    .is_some_and(|w| w.kind == WS_MENU && self.shown(s))
            });
            if let Some(m) = menu
                && self.hit() != Some(m)
            {
                self.close(m);
                if self.grab.is_some() {
                    // Another task still owns the original buttons and their releases.
                    self.dismissed |= pressed;
                } else {
                    self.swallow = true;
                }
            }
        }
        let buttons = buttons & !self.dismissed;
        if (masked != 0 || self.dismissed != 0) && buttons == self.buttons && old == self.ptr {
            return;
        }
        let pressed = buttons & !self.buttons;
        self.buttons = buttons;
        if self.swallow {
            self.swallow = buttons != 0;
            return;
        }
        if pressed != 0 && self.grab.is_none() && self.shell_press(pressed) {
            self.swallow = true;
            return;
        }
        if pressed != 0
            && self.grab.is_none()
            && let Some(s) = self.frame_at_pointer()
        {
            self.set_focus(Some(s));
            if self.focus != Some(s) {
                self.swallow = true;
                return;
            }
            self.engaged = true;
            if let Some(win) = self.window(s) {
                let (lx, ly) = win.local(self.ptr);
                let (w, h, wx, wy) = (win.w, win.h, win.x, win.y);
                let origin = win.restore.map_or((wx, wy), |r| (r.x, r.y));
                let edges = win.edges(self.ptr);
                let bar = ly < 0 && edges == 0;
                let close = win.on_close(self.ptr);
                let max = win.on_max(self.ptr);
                let min = win.on_min(self.ptr);
                let (now, ptr) = (self.now, self.ptr);
                let double = bar
                    && self.click.is_some_and(|(c, t, (cx, cy))| {
                        c == s
                            && now.saturating_sub(t) <= DOUBLE_MS
                            && (cx - ptr.0).abs() <= DOUBLE_PX
                            && (cy - ptr.1).abs() <= DOUBLE_PX
                    });
                if pressed & 1 != 0 {
                    let button = close || max || min;
                    self.click = (bar && !button && !double).then_some((s, now, ptr));
                }
                self.grab = if (0..w as i64).contains(&lx) && (0..h as i64).contains(&ly) {
                    Some(Grab::Content(s))
                } else if pressed & 1 == 0 {
                    None
                } else if close {
                    self.request_close(s);
                    None
                } else if min {
                    self.minimise(s);
                    self.swallow = true;
                    None
                } else if max || double {
                    self.toggle_max(s);
                    None
                } else if edges != 0 {
                    Some(Grab::Resize {
                        slot: s,
                        edges,
                        at: self.ptr,
                        frame: (wx, wy, w as i64, h as i64),
                    })
                } else if bar {
                    Some(Grab::Move {
                        slot: s,
                        source,
                        origin,
                        moved: false,
                        dx: self.ptr.0 - wx,
                        dy: self.ptr.1 - wy,
                    })
                } else {
                    None
                };
            }
        }
        if self.swallow {
            return;
        }
        match self.grab {
            Some(Grab::Move {
                slot,
                source,
                origin,
                moved,
                mut dx,
                dy,
            }) => {
                if !moved && self.ptr != old && pressed & 1 == 0 {
                    self.click = None;
                    if let Some(win) = self.window(slot)
                        && let Some(r) = win.restore
                    {
                        // Keep the same fraction of the title bar beneath the pointer.
                        dx = dx * (r.w as i64 + 2 * BORDER) / win.outer().2;
                        if !self.set_size(slot, r.w, r.h) {
                            self.cancel_grab(slot);
                            self.swallow = buttons != 0;
                            return;
                        }
                        if let Some(win) = &mut self.wins[slot] {
                            win.restore = None;
                        }
                    }
                    self.grab = Some(Grab::Move {
                        slot,
                        source,
                        origin,
                        moved: true,
                        dx,
                        dy,
                    });
                }
                // The parent can move by keyboard during a child grab. Only apply
                // the pointer anchor on axes the pointer actually moved along.
                let (mut x, mut y) = (self.ptr.0 - dx, self.ptr.1 - dy);
                if let Some(w) = self.window(slot).filter(|w| w.parent.is_some()) {
                    if self.ptr.0 == old.0 {
                        x = w.x;
                    }
                    if self.ptr.1 == old.1 {
                        y = w.y;
                    }
                }
                self.move_to(slot, x, y);
                if buttons & 1 == 0
                    && let Some(frame) = self.snap_preview()
                {
                    self.snap(slot, frame);
                }
            }
            Some(Grab::Resize {
                slot,
                edges,
                at,
                frame,
            }) => self.drag_edges(slot, edges, at, frame),
            Some(Grab::Content(slot)) => {
                let held = self.owned_buttons & buttons;
                let kind = if held != self.owned_buttons {
                    QueueKind::Release
                } else if pressed != 0 {
                    QueueKind::Press
                } else {
                    QueueKind::Motion
                };
                if self.pointer_event(slot, held | pressed, kind) {
                    self.owned_buttons = held | pressed;
                } else if kind == QueueKind::Release && pressed != 0 {
                    // A mixed report may lack room for the new press. The
                    // release is already reserved at this report's position.
                    self.pointer_event(slot, held, QueueKind::Release);
                    self.owned_buttons = held;
                }
                if self.owned_buttons == 0 {
                    self.end_grab();
                }
                return;
            }
            None => {
                let over = self.hit().filter(|&s| {
                    self.window(s).is_some_and(|w| {
                        let (x, y) = w.local(self.ptr);
                        (0..w.w as i64).contains(&x) && (0..w.h as i64).contains(&y)
                    })
                });
                if let Some(s) = over {
                    // Held buttons from outside content or a rejected press are not ours.
                    self.pointer_event(s, 0, QueueKind::Motion);
                }
            }
        }
        if buttons & 1 == 0 {
            self.end_grab();
        }
    }

    /// `dz` steps of the mouse wheel (positive toward the user): during a press held in a
    /// content that window gets a wheel event and during a move or resize nobody; else an open
    /// launcher under the pointer scrolls its list, or the window under it gets a wheel event.
    /// Focus and stacking stay (GUI9).
    pub fn wheel(&mut self, dz: i32) {
        if dz == 0 || self.switching.is_some() {
            return;
        }
        let (px, py) = self.ptr;
        let target = match self.grab {
            Some(Grab::Content(s)) => Some(s),
            Some(_) => return,
            None => None,
        };
        if target.is_none()
            && matches!(
                self.chrome,
                Some(Chrome::Launcher | Chrome::More | Chrome::Alerts | Chrome::Menu)
            )
            && let Some((x, y, w, h)) = self.popup()
            && Rect::new(x, y, w, h).contains(px, py)
        {
            if self.chrome == Some(Chrome::Menu) {
                self.menu_list.wheel(dz); // a menu over a window keeps its wheel (GUI56)
            } else if self.chrome == Some(Chrome::Alerts) {
                self.first_alert = ui::wheel_top(
                    self.first_alert,
                    dz,
                    self.history.len().saturating_sub(self.alert_rows()),
                );
            } else if self.chrome == Some(Chrome::More) {
                self.more.wheel(dz);
            } else {
                let grid = self.drawer_grid();
                self.drawer.wheel(dz, grid);
            }
            return self.damage_shell();
        }
        if let Some(s) = target.or_else(|| self.hit())
            && let Some((x, y)) = self.local_ptr(s)
        {
            self.send(s, Event::Wheel { x, y, dz });
        }
    }

    /// Consume at most one request after composition, including frames without damage.
    /// The writer returns the name only after the guest drive commits the whole file.
    pub fn capture(
        &mut self,
        s: &Surface,
        save: impl FnOnce(&[u8]) -> Option<alloc::string::String>,
    ) {
        let Some(request) = self.capture.take() else {
            return;
        };
        if self.live_session || self.capture_blocked() {
            return;
        }
        let (x0, y0, x1, y1) = match request {
            Capture::Screen => (0, 0, s.width(), s.height()),
            Capture::Window(id) => {
                let Some(win) = self
                    .focus
                    .and_then(|slot| self.window(slot))
                    .filter(|w| w.id == id)
                else {
                    return;
                };
                let (x, y, w, h) = win.outer();
                let edge = |v: i64, end: usize| (v.max(0) as usize * self.scale).min(end);
                (
                    edge(x, s.width()),
                    edge(y, s.height()),
                    edge(x + w, s.width()),
                    edge(y + h, s.height()),
                )
            }
        };
        let (w, h) = (x1 - x0, y1 - y0);
        let mut ppm = alloc::format!("P6\n{w} {h}\n255\n").into_bytes();
        // Surface dimensions are bounded. Refuse images larger than one journal.
        let bytes = w * h * 3;
        use crate::journal::{BLK, MAX_BLKS, capacity};
        if bytes == 0
            || ppm.len() + bytes > capacity(MAX_BLKS) * BLK
            || ppm.try_reserve_exact(bytes).is_err()
        {
            return;
        }
        for y in y0..y1 {
            for &pixel in s.row(y, x0, x1) {
                ppm.extend_from_slice(&s.pack(pixel).to_be_bytes()[1..]);
            }
        }
        if let Some(name) = save(&ppm) {
            self.post(b"Screenshot saved", name.as_bytes());
        }
    }
}
