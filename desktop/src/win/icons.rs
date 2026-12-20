//! GUI34: two fixed rasters per asset. Larger displays sample the larger raster.
use super::*;
use crate::{app::Icon, look::Target};

const MASK: usize = 16 * 16 + 32 * 32;
const MARK: usize = (24 * 24 + 48 * 48) * 4;
const RAW: &[u8; MARK + 8 * MASK] = include_bytes!("icons.raw");

#[derive(Clone, Copy)]
pub(super) enum Symbol {
    Close,
    Min,
    Max,
    Restore,
    Network,
    Update,
    Bell,
    Check,
    Agent,
}

impl Desk {
    /// Replace the entire catalogue, including for an empty or failed scan.
    pub fn set_icons(&mut self, icons: Vec<(Vec<u8>, Icon)>) {
        if self.icons != icons {
            self.icons = icons;
            self.damage((0, 0, self.w, self.h));
        }
    }

    pub(super) fn app_icon(
        &self,
        s: &mut Surface,
        name: &[u8],
        x: i64,
        y: i64,
        size: usize,
    ) -> bool {
        let Some((_, icon)) = self.icons.iter().find(|(n, _)| n == name) else {
            return false;
        };

        self.paint(s, (x, y), size, icon.bytes(), None);
        true
    }

    pub(super) fn launcher(&self, s: &mut Surface, x: i64, y: i64) {
        self.paint(s, (x, y), 24, &RAW[..MARK], None);
    }

    pub(super) fn symbol(&self, s: &mut Surface, icon: Symbol, x: i64, y: i64, fg: u32) {
        if matches!(icon, Symbol::Agent) {
            self.paint(s, (x, y), 16, include_bytes!("AgentPanel.raw"), None);
            return;
        }
        let start = MARK + icon as usize * MASK;
        self.paint(s, (x, y), 16, &RAW[start..start + MASK], Some(fg));
    }

    // Only the launcher uses a 24/48 pair. Sample at pixel centres, with no
    // per-frame allocation or guest image decoder.
    fn paint(
        &self,
        s: &mut Surface,
        (x, y): (i64, i64),
        size: usize,
        bytes: &[u8],
        ink: Option<u32>,
    ) {
        let base = if size == 24 { 24 } else { 16 };
        let channels = if ink.is_some() { 1 } else { 4 };
        let split = base * base * channels;
        if bytes.len() != 5 * split {
            return;
        }
        let side = size * self.scale;
        let (src, data) = if side == base {
            (base, &bytes[..split])
        } else {
            (2 * base, &bytes[split..])
        };
        let sample = |v: usize| (2 * v + 1) * src / (2 * side);
        let k = self.scale as i64;
        for row in 0..side {
            let start = sample(row) * src;
            for col in 0..side {
                let i = (start + sample(col)) * channels;
                let (rgb, alpha) = match ink {
                    Some(fg) => (fg, data[i]),
                    None => (
                        u32::from_be_bytes([0, data[i], data[i + 1], data[i + 2]]),
                        data[i + 3],
                    ),
                };
                s.blend(x * k + col as i64, y * k + row as i64, rgb, alpha);
            }
        }
    }

    pub(super) fn task_button(
        &self,
        c: &mut Canvas,
        r: Rect,
        name: &[u8],
        title: &[u8],
        focus: bool,
        enabled: bool,
    ) {
        let (x, y, w, h) = r.parts();
        if !self.icons.iter().any(|(n, _)| n == name) {
            ui::button(c, r, title, focus, enabled);
            return;
        }
        c.chrome(r, ui::pal().bg, focus);
        self.app_icon(c.pixels(), name, x + 5, y + (h - 16) / 2, 16);
        c.text(
            x + 24,
            y + (h - LINE) / 2,
            title,
            usize::try_from((w - 28) / look::CELL).unwrap_or(0),
            if enabled { ui::pal().fg } else { ui::pal().dim },
        );
    }
}
