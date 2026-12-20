//! GUI34. Layout matches tools/scripts/gui34_icons.ps1. Each application has
//! 16, 32 and 64 px RGBA rasters, then each symbol has 16 and 32 px coverage.
use super::*;
use crate::{app::Icon, look::Target};

const MASK: usize = 16 * 16 + 32 * 32;
const APP: usize = (MASK + 64 * 64) * 4;
const RAW: &[u8; 3 * APP + 9 * MASK] = include_bytes!("icons.raw");

#[derive(Clone, Copy)]
pub(super) enum Symbol {
    Close,
    Min,
    Max,
    Restore,
    Network,
    Update,
    Agent,
    Bell,
    Check,
}

fn raster(bytes: &[u8], side: usize, rgba: bool) -> Option<&[u8]> {
    let channels = if rgba { 4 } else { 1 };
    let start = match side {
        16 => 0,
        32 => 16 * 16,
        64 if rgba => MASK,
        _ => return None,
    } * channels;
    bytes.get(start..start + side * side * channels)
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
        let k = self.scale as i64;
        let side = size * self.scale;
        let start = *icon as usize * APP;
        let Some(data) = raster(&RAW[start..start + APP], side, true) else {
            return false;
        };
        for (i, p) in data.as_chunks::<4>().0.iter().enumerate() {
            s.blend(
                x * k + (i % side) as i64,
                y * k + (i / side) as i64,
                u32::from_be_bytes([0, p[0], p[1], p[2]]),
                p[3],
            );
        }
        true
    }

    pub(super) fn symbol(&self, s: &mut Surface, icon: Symbol, x: i64, y: i64, fg: u32) {
        let k = self.scale as i64;
        let side = 16 * self.scale;
        let start = 3 * APP + icon as usize * MASK;
        if let Some(data) = raster(&RAW[start..start + MASK], side, false) {
            for (i, &a) in data.iter().enumerate() {
                s.blend(x * k + (i % side) as i64, y * k + (i / side) as i64, fg, a);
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gui34_bounds() {
        for side in [16, 32, 64] {
            let data = raster(RAW, side, true).unwrap();
            assert_eq!(data.len(), side * side * 4);
            assert!(raster(&RAW[..data.len() - 1], side, true).is_none());
        }
        assert!(raster(RAW, usize::MAX, true).is_none());
        assert!(raster(RAW, 64, false).is_none());
    }
}
