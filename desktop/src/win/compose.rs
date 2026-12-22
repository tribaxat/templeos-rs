//! Composition of the damaged area onto the screen (AD11).
use super::*;

impl Desk {
    /// Composes the damaged area onto `s`, a surface of the screen's size: the background, the
    /// windows from the bottom up with their frames and contents, then the pointer. Returns the
    /// area changed, `None` when nothing was damaged.
    pub fn compose(&mut self, s: &mut Surface) -> Option<Area> {
        let snap = self.snap_preview();
        if snap != self.drawn_snap {
            for frame in [snap, self.drawn_snap].into_iter().flatten() {
                self.damage(frame);
            }
            self.drawn_snap = snap;
        }
        let hot = self.hot();
        if hot != self.drawn_hot {
            for (_, b) in [hot, self.drawn_hot].into_iter().flatten() {
                self.damage(b);
            }
            self.drawn_hot = hot;
        }
        let cursor = self.cursor();
        if cursor != self.drawn_cursor {
            self.damage_pointer(self.ptr);
            self.drawn_cursor = cursor;
        }
        let (x0, y0, x1, y1) = self.damage.take()?;
        let k = self.scale as i64;
        let (sw, sh) = (s.width() as i64, s.height() as i64);
        let a = Area {
            x0: (x0 * k).clamp(0, sw) as usize,
            y0: (y0 * k).clamp(0, sh) as usize,
            // The strip a screen size not divisible by the scale leaves is background.
            x1: if x1 >= self.w {
                sw
            } else {
                (x1 * k).clamp(0, sw)
            } as usize,
            y1: if y1 >= self.h {
                sh
            } else {
                (y1 * k).clamp(0, sh)
            } as usize,
        };
        if a.x0 >= a.x1 || a.y0 >= a.y1 {
            return None;
        }
        s.set_clip(Some(a));
        // The desk: a gradient from top to bottom, one colour a line.
        let pal = ui::pal();
        for row in a.y0..a.y1 {
            let t = (row * 255 / sh.max(1) as usize) as u8;
            s.fill(
                0,
                row as i64,
                sw,
                1,
                look::mix(pal.desk_top, pal.desk_bottom, t),
            );
        }
        let mut look = core::mem::take(&mut self.look);
        self.draw_windows(s, &mut look, a);
        if let Some((x, y, w, h)) = snap {
            let (x, y, w, h, t) = (x * k, y * k, w * k, h * k, 3 * k);
            s.fill(x, y, w, t, pal.focus);
            s.fill(x, y + h - t, w, t, pal.focus);
            s.fill(x, y, t, h, pal.focus);
            s.fill(x + w - t, y, t, h, pal.focus);
        }
        self.draw_shell(s, &mut look);
        self.look = look;
        // The pointer: white, black edged, its hot spot on the pointer.
        let (px, py) = self.ptr;
        let (art, hot, transpose, mirror) = cursor.art();
        for (row, line) in art.iter().enumerate() {
            for (col, &b) in line.iter().enumerate() {
                let c = match b {
                    b'X' => 0,
                    b'o' => 0xFF_FFFF,
                    _ => continue,
                };
                let (mut dx, mut dy) = (col as i64 - hot.0, row as i64 - hot.1);
                if transpose {
                    (dx, dy) = (dy, dx);
                }
                if mirror {
                    dx = -dx;
                }
                s.fill((px + dx) * k, (py + dy) * k, k, k, c);
            }
        }
        s.set_clip(None);
        Some(a)
    }

    // Return the frame painting locals before drawing the shell on the 32 KiB syscall stack.
    pub(super) fn draw_windows(&self, s: &mut Surface, look: &mut Look, a: Area) {
        let k = self.scale as i64;
        let hot = self.drawn_hot;
        for (slot, win) in self.stack() {
            let (x, y, w, h) = win.outer();
            let shadowed = (x - SHADOW, y - SHADOW, w + 2 * SHADOW, h + 2 * SHADOW + 2);
            if !self.shown(slot) || misses(a, shadowed, k) {
                continue;
            }
            let p = (x * k, y * k, w * k, h * k);
            // The focused window: a lighter frame and title bar, bright title text and an
            // accent line under the title bar, so it differs in shape as well as colour.
            let on = self.focus == Some(slot);
            let (frame, bar, fg) = if on {
                (ui::pal().frame_on, ui::pal().bar_on, ui::pal().fg)
            } else {
                (ui::pal().frame, ui::pal().idle_bar, ui::pal().dim)
            };
            look::shadow(s, p, SHADOW * k, 2 * k);
            look.round(s, p, RADIUS * k, frame, true, true);
            look.round(s, (p.0, p.1, p.2, TITLE * k), RADIUS * k, bar, true, false);
            if on {
                s.fill(p.0, p.1 + (TITLE - 1) * k, p.2, k, ui::pal().focus);
            }
            let mut buf = [0u8; 32];
            let at = (x + 12, y + (TITLE - LINE) / 2);
            let close = win.close_box();
            let max = win.max_box();
            let min = win.min_box();
            let buttons = [max, min].iter().flatten().count() as i64 * CLOSE;
            let room = w - 24 - close.map_or(0, |_| CLOSE + CLOSE_GAP) - buttons;
            // A not-responding mark keeps its room; the title is cut before it (GUI4).
            let mark = if win.hung {
                look.width(Face::Sans, HUNG).min(room)
            } else {
                0
            };
            let drawn = look.text(s, Face::Sans, at, k, win.shown(&mut buf), room - mark, fg);
            if win.hung {
                look.text(
                    s,
                    Face::Sans,
                    (at.0 + drawn, at.1),
                    k,
                    HUNG,
                    room - drawn,
                    fg,
                );
            }
            // The button under the pointer: the close button white on red, the others on a
            // lighter square.
            let lit = |b: Option<(i64, i64, i64, i64)>| b.is_some_and(|b| hot == Some((slot, b)));
            for (bx, by, bw, _) in [max, min].into_iter().flatten().filter(|&b| lit(Some(b))) {
                s.fill(bx * k, by * k, bw * k, bw * k, ui::pal().button_hot);
            }
            // The close button: a cross.
            if let Some((bx, by, bw, _)) = close {
                let (bx, by, bw) = (bx * k, by * k, bw * k);
                let fg = if lit(close) {
                    s.fill(bx, by, bw, bw, ui::pal().close_hot);
                    0xFF_FFFF
                } else {
                    fg
                };
                let arm = bw / 2;
                let pad = (bw - arm - k) / 2;
                for i in 0..arm {
                    s.fill(bx + pad + i, by + pad + i, k + 1, k, fg);
                    s.fill(bx + bw - pad - k - 1 - i, by + pad + i, k + 1, k, fg);
                }
            }
            // The maximise button: a square, or two overlapping ones while maximised.
            if let Some((bx, by, bw, _)) = max {
                let (bx, by, bw) = (bx * k, by * k, bw * k);
                let square = |s: &mut Surface, x: i64, y: i64, d: i64| {
                    s.fill(x, y, d, k, fg);
                    s.fill(x, y + d - k, d, k, fg);
                    s.fill(x, y, k, d, fg);
                    s.fill(x + d - k, y, k, d, fg);
                };
                if win.maximised() {
                    let (d, o) = (bw * 3 / 8, bw / 8);
                    square(s, bx + bw / 4 + o, by + bw / 4, d);
                    square(s, bx + bw / 4, by + bw / 4 + o, d);
                } else {
                    square(s, bx + bw / 4, by + bw / 4, bw / 2);
                }
            }
            // The minimise button: a line along the bottom of where the square would be.
            if let Some((bx, by, bw, _)) = min {
                let (bx, by, bw) = (bx * k, by * k, bw * k);
                s.fill(bx + bw / 4, by + bw * 3 / 4 - k, bw / 2, k, fg);
            }
            s.blit(
                (x + BORDER) * k,
                (y + TITLE) * k,
                win.w,
                &win.px,
                self.scale,
            );
        }
    }
}
