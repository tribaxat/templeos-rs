//! Drawing of the panel, its tasks and status, and window damage (AD12).
use super::*;

impl Desk {
    // Keep the task and status drawing frames separate on the process kernel stack.
    pub(super) fn draw_tasks(&self, c: &mut Canvas, at: Option<usize>) {
        let layout = self.layout();
        let n = layout.buttons;
        for (i, &item) in self.items().iter().take(layout.visible).enumerate() {
            let r = self.element(i + 1);
            let (x, _, w, _) = r.parts();
            let slot = match item {
                Item::Task(slot) => slot,
                Item::Pin(_) => {
                    // A pinned application without a window: no running line (GUI56).
                    let name = self.item_label(item);
                    self.task_button(c, r, &name, &name, at == Some(i + 1), true);
                    continue;
                }
            };
            let mut buf = [0u8; 32];
            let Some(win) = self.window(slot) else {
                continue;
            };
            let mut label = [0u8; LABEL];
            let t = win.task_label(&mut buf, &mut label);
            // A minimised window's task button is dim (GUI6).
            self.task_button(c, r, &win.app, t, at == Some(i + 1), !win.minimised);
            // Running: a line along the bottom; attention: a bar along the top (GUI56).
            c.fill(Rect::new(x + 4, PANEL - 6, w - 8, 1), ui::pal().dim);
            if self.wants_attention(slot) {
                c.fill(Rect::new(x + 4, 5, w - 8, 2), ui::pal().fault);
            }
            if self.focus.map(|s| self.root(s)) == Some(slot) {
                // The window with the keyboard focus: a bar under its task's name.
                c.fill(Rect::new(x + 10, PANEL - 3, w - 20, 2), ui::pal().focus);
            }
        }
        if n > layout.visible {
            ui::button(c, self.element(n), b"More", at == Some(n), true);
        }
    }

    pub(super) fn draw_status(&self, c: &mut Canvas, at: Option<usize>) {
        if self.live_session {
            let warning = self.live_warning();
            c.mono(
                self.w - self.clock_room() - AGENT_W - self.notice_room(),
                (PANEL - LINE) / 2,
                warning,
                warning.len(),
                ui::pal().fg,
            );
        }
        if let Some(d) = self.clock {
            let label = alloc::format!(
                "{:02}:{:02}  {}-{:02}-{:02}",
                d.hour,
                d.minute,
                d.year,
                d.month,
                d.day
            );
            ui::button(
                c,
                self.element(self.power_index() - 1),
                if self.clock_room() == CLOCK_W {
                    label.as_bytes()
                } else {
                    &label.as_bytes()[..5]
                },
                at == Some(self.power_index() - 1) || self.chrome == Some(Chrome::Calendar),
                true,
            );
        }
        let agent = self.agent_index();
        let button = self.element(agent);
        c.chrome(button, ui::pal().bg, at == Some(agent));
        let (x, y, _, h) = button.parts();
        self.symbol(
            c.pixels(),
            icons::Symbol::Agent,
            x + 3,
            y + (h - 16) / 2,
            ui::pal().fg,
        );
        c.text(x + 21, y + (h - LINE) / 2, b"Agent", 5, ui::pal().fg);
        let power = self.power_index();
        let open = self.chrome == Some(Chrome::Power);
        let r = self.element(power);
        ui::button(c, r, b"", at == Some(power) || open, true);
        // The power sign: a ring of radius 6 open at the top, and a bar into the gap (its tip
        // says `Power`).
        let (rx, ry, rw, rh) = r.parts();
        let (cx, cy) = (rx + rw / 2, ry + rh / 2 + 1);
        for dy in -6..=6_i64 {
            for dx in -6..=6_i64 {
                let d = dx * dx + dy * dy;
                if (20..=36).contains(&d) && !(dy < 0 && dx.abs() <= 2) {
                    c.fill(Rect::new(cx + dx, cy + dy, 1, 1), ui::pal().fg);
                }
            }
        }
        c.fill(Rect::new(cx, cy - 8, 1, 8), ui::pal().fg);
        if self.alerts_button() {
            let n = self.layout().buttons;
            ui::button(
                c,
                self.element(n + 1),
                if self.quiet { b"Muted" } else { b"Alerts" },
                at == Some(n + 1),
                true,
            );
        }
    }

    /// Draws the panel and open shell elements over the windows.
    pub(super) fn draw_shell(&self, s: &mut Surface, look: &mut Look) {
        self.draw_box(s, look, (0, self.h - PANEL, self.w, PANEL), |c| {
            let at = match self.chrome {
                Some(Chrome::Panel(i)) => Some(i),
                _ => None,
            };
            c.fill(Rect::new(0, 0, self.w, PANEL), ui::pal().panel_bg);
            c.fill(Rect::new(0, 0, self.w, 1), ui::pal().edge);
            let apps = self.element(0);
            if at == Some(0) {
                c.chrome(apps, ui::pal().bg, true);
            }
            let (x, _, w, _) = apps.parts();
            self.launcher(c.pixels(), x + (w - 24) / 2, (PANEL - 24) / 2);
            for n in 1..=4 {
                let r = self.workspace_button(n);
                let (x, _, width, _) = r.parts();
                c.chrome(r, ui::pal().bg, n == self.workspace);
                c.mono(
                    x + (width - look::CELL) / 2,
                    (PANEL - LINE) / 2,
                    &[b'0' + n],
                    1,
                    ui::pal().fg,
                );
            }
            self.draw_tasks(c, at);
            self.draw_status(c, at);
            self.draw_indicators(c, at);
        });
        let alerts = self.chrome == Some(Chrome::Alerts) && self.switching.is_none();
        let (x, y, w, h) = self.toast_area();
        let start = if alerts { self.first_alert } else { 0 };
        let rows = if alerts { self.alert_rows() } else { 3 };
        if alerts && let Some(p) = self.popup() {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                self.symbol(c.pixels(), icons::Symbol::Bell, 8, 10, ui::pal().fg);
                c.text(28, 10, b"Notifications", 16, ui::pal().fg);
                ui::button(
                    c,
                    silence_button(),
                    if self.quiet { b"Unmute" } else { b"Silence" },
                    true,
                    true,
                );
            });
        }
        for (i, n) in self.history.iter().skip(start).take(rows).enumerate() {
            let top = if alerts {
                self.h - PANEL - 4 - (rows.min(self.history.len()) - i) as i64 * ALERT_ROW
            } else if self.now < n.until {
                y + h - (i + 1) as i64 * ALERT_ROW
            } else {
                continue; // an older card may be a lasting one
            };
            self.draw_box(s, look, (x, top, w, ALERT_ROW - 2), |c| {
                c.chrome(Rect::new(0, 0, w, ALERT_ROW - 2), ui::pal().bg, false);
                let inset = 10.min((w - n.title.len() as i64 * look::CELL) / 2);
                c.mono(inset, 3, &n.title, crate::app::NAME_MAX, ui::pal().focus);
                let (first, second) = alert_lines(&n.body);
                c.mono(10, 3 + LINE, first, ALERT_COLS, ui::pal().fg);
                c.mono(10, 3 + 2 * LINE, second, ALERT_COLS, ui::pal().fg);
            });
        }
        if alerts {
            return;
        }
        let Some(p) = self.popup() else {
            if let Some((r, label)) = self.tip() {
                self.draw_box(s, look, r, |c| {
                    c.chrome(Rect::new(0, 0, r.2, r.3), ui::pal().bg, false);
                    c.mono(6, 3, &label, label.len(), ui::pal().fg);
                });
            }
            return;
        };
        if let Some(selected) = self.switching {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                c.text(12, 3, b"Windows", 12, ui::pal().dim);
                let rows = self.switch_rows();
                let at = self.mru().position(|s| s == selected).unwrap_or(0);
                let first = (at + 1).saturating_sub(rows);
                for (i, slot) in self.mru().skip(first).take(rows).enumerate() {
                    let Some(win) = self.window(slot) else {
                        continue;
                    };
                    let y = HEADER + (LINE + 4) * i as i64;
                    if slot == selected {
                        c.fill(Rect::new(6, y, p.2 - 12, LINE + 4), ui::pal().sel);
                    }
                    let mut buf = [0; 32];
                    let inset = if self.app_icon(c.pixels(), &win.app, 12, y + 2, 16) {
                        20
                    } else {
                        0
                    };
                    let cols = ((p.2 - 24 - inset) / look::CELL).max(0) as usize;
                    let label = win.shown(&mut buf);
                    if win.minimised {
                        c.text(p.2 - 100, y + 2, b"Minimised", 10, ui::pal().dim);
                    }
                    c.text(
                        12 + inset,
                        y + 2,
                        label,
                        cols.saturating_sub(if win.minimised { 12 } else { 0 }),
                        ui::pal().fg,
                    );
                }
            });
        } else if self.chrome == Some(Chrome::Launcher) {
            self.draw_drawer(s, look);
        } else if self.chrome == Some(Chrome::More) {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                c.text(8, 3, b"More windows", 24, ui::pal().dim);
                self.more.draw(c, true);
            });
        } else if self.chrome == Some(Chrome::Menu) {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                let title = self.menu.as_ref().map_or(&[][..], |m| &m.app[..]);
                c.text(8, 3, title, 24, ui::pal().dim);
                self.menu_list.draw(c, true);
            });
        } else if self.chrome == Some(Chrome::Power) {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                let title = self.power_title();
                let cols = usize::try_from((p.2 - 16) / look::CELL).unwrap_or(0);
                self.symbol(c.pixels(), icons::Symbol::Check, 8, 3, ui::pal().fg);
                c.text(28, 3, &title, cols.saturating_sub(3), ui::pal().dim);
                self.power_list.draw(c, true);
            });
        } else if self.chrome == Some(Chrome::Calendar)
            && let Some(d) = self.clock
        {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                let months = [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ];
                let title = alloc::format!("{} {}", months[usize::from(d.month - 1)], d.year);
                c.text(14, 8, title.as_bytes(), 24, ui::pal().fg);
                for (col, name) in [b"Su", b"Mo", b"Tu", b"We", b"Th", b"Fr", b"Sa"]
                    .iter()
                    .enumerate()
                {
                    c.mono(16 + col as i64 * 32, 32, *name, 2, ui::pal().dim);
                }
                for day in 1..=d.days {
                    let cell = i64::from(d.first + day - 1);
                    let (x, y) = (16 + cell % 7 * 32, 54 + cell / 7 * 23);
                    let fg = if day == d.day {
                        c.fill(Rect::new(x - 5, y - 2, 26, 20), ui::pal().focus);
                        ui::pal().bg
                    } else {
                        ui::pal().fg
                    };
                    let digits = [b'0' + day / 10, b'0' + day % 10];
                    if day < 10 {
                        c.mono(x + 4, y, &digits[1..], 1, fg);
                    } else {
                        c.mono(x, y, &digits, 2, fg);
                    }
                }
            });
        } else if self.chrome == Some(Chrome::Keys) {
            // Drawn from the table itself, so the list cannot go stale (GUI23).
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                c.text(12, 3, b"Keys", 24, ui::pal().dim);
                let rows = self.keys_top..self.keys_top + self.key_rows();
                for (i, row) in rows.enumerate() {
                    let ((mods, code), act) = (self.keys.key(row), GLOBAL_KEYS[row].2);
                    let y = HEADER + LINE * i as i64;
                    c.text(
                        12,
                        y,
                        &binding_name((mods, code)),
                        KEY_COLS,
                        ui::pal().focus,
                    );
                    let x = 12 + (KEY_COLS as i64 + 1) * look::CELL;
                    c.text(x, y, act.label(), LABEL_COLS, ui::pal().fg);
                }
            });
        } else {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                for (i, line) in AGENT_TEXT.iter().enumerate() {
                    c.text(10, 6 + LINE * i as i64, line, 30, ui::pal().fg);
                }
                ui::button(c, agent_close(), b"Close", true, true);
            });
        }
    }

    /// Draws `f` into a box of `ui::BG` at `(x, y, w, h)`, at the screen's resolution with
    /// `look`, and copies it; nothing when the heap has no room for it.
    pub(super) fn draw_box(
        &self,
        s: &mut Surface,
        look: &mut Look,
        (x, y, w, h): (i64, i64, i64, i64),
        f: impl FnOnce(&mut Canvas),
    ) {
        let k = self.scale;
        if misses(s.clip_area(), (x, y, w, h), k as i64) {
            return;
        }
        let (w, h) = (w.max(0) as usize * k, h.max(0) as usize * k);
        let mut px = Vec::new();
        if w == 0 || px.try_reserve_exact(w * h).is_err() {
            return;
        }
        px.resize(w * h, ui::pal().bg);
        if let Some(c) = Canvas::new(&mut px, w) {
            f(&mut c.styled(look, k));
        }
        s.blit(x * k as i64, y * k as i64, w, &px, 1);
    }

    pub(super) fn damage(&mut self, (x, y, w, h): (i64, i64, i64, i64)) {
        let r = (x, y, x + w, y + h);
        self.damage = Some(match self.damage {
            Some(d) => (d.0.min(r.0), d.1.min(r.1), d.2.max(r.2), d.3.max(r.3)),
            None => r,
        });
    }

    /// The window's frame and its shadow.
    pub(super) fn damage_window(&mut self, slot: usize) {
        if self.active(slot)
            && let Some((x, y, w, h)) = self.window(slot).map(Window::outer)
        {
            self.damage((x - SHADOW, y - SHADOW, w + 2 * SHADOW, h + 2 * SHADOW + 2));
        }
    }
}
