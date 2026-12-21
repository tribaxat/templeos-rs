//! Anti-aliased text and shapes of the modern desktop (D18, docs/AD12-Look.md): two faces
//! parsed by `fontdue`, a proportional one for labels and a monospace one in 8-pixel cells for
//! text that is edited, a bounded cache of their glyphs, and rounded rectangles whose corners
//! `tiny-skia` rasterizes. The kernel's window service and the applications that include this
//! file beside `ui.rs` draw with it. A face that is missing, too large, corrupt or lacking a
//! printable ASCII character is replaced by the 8x8 font of `font.rs`, scaled, and the reason is
//! kept for the owner to log; the layout is the same either way. Text is printable ASCII: every
//! other byte is drawn as `?`, as the text policy of docs/AD11-Display.md says.
use crate::font::FONT;
use alloc::vec::Vec;
use fontdue::{Font, FontSettings};

/// Where text and shapes are drawn, in pixels: blending a colour over a pixel at a coverage,
/// and filling. Both clip to the target.
pub trait Target {
    /// Blends `rgb` (`0xRRGGBB`) over pixel `(x, y)` at coverage `a` of 255.
    fn blend(&mut self, x: i64, y: i64, rgb: u32, a: u8);
    fn fill(&mut self, x: i64, y: i64, w: i64, h: i64, rgb: u32);
}

/// `src` over `dst` at coverage `a` of 255, each `0xRRGGBB`.
pub fn mix(dst: u32, src: u32, a: u8) -> u32 {
    let a = u32::from(a);
    let ch = |s: u32| {
        let (s, d) = (src >> s & 0xFF, dst >> s & 0xFF);
        (s * a + d * (255 - a) + 127) / 255
    };
    ch(16) << 16 | ch(8) << 8 | ch(0)
}

/// The largest font file accepted, checked before it is parsed.
pub const FONT_MAX: usize = 1 << 20;
/// Height of a line of text in logical pixels, and where its baseline lies below the top.
pub const LINE: i64 = 16;
const ASCENT: i64 = 12;
/// The faces' size in logical pixels.
const SIZE: f32 = 13.0;
/// Width of a monospace cell, and of every character of the 8x8 fallback.
pub const CELL: i64 = 8;
/// Glyph sets (a face at a size) and coverage bytes the cache holds at most; past either it
/// starts again empty, so a burst of new sizes costs time, never memory.
const SETS: usize = 8;
const BYTES: usize = 2 << 20;
/// Corner masks kept, and the largest radius drawn.
const CORNERS: usize = 8;
const RADIUS: i64 = 64;
/// Printable ASCII: the characters each face must have and the cache holds.
const FIRST: u8 = 0x20;
const LAST: u8 = 0x7E;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    Sans,
    Mono,
}

struct Glyph {
    /// The bitmap's left edge from the pen and its top edge from the baseline.
    x: i64,
    y: i64,
    w: usize,
    cov: Vec<u8>,
    /// The advance in 1/64 pixel.
    adv: i64,
}

struct Set {
    face: Face,
    k: i64,
    glyphs: Vec<Option<Glyph>>,
}

#[derive(Default)]
pub struct Look {
    sans: Option<Font>,
    mono: Option<Font>,
    /// Why a face fell back to the 8x8 font.
    why: [Option<&'static str>; 2],
    sets: Vec<Set>,
    bytes: usize,
    corners: Vec<(i64, Vec<u8>)>,
    /// Set by `warm`: a glyph or corner not in the cache is then left out, never rasterized.
    frozen: bool,
}

/// A face from a font file, or why it cannot be used.
fn parse(bytes: &[u8]) -> Result<Font, &'static str> {
    if bytes.is_empty() {
        return Err("missing");
    }
    if bytes.len() > FONT_MAX {
        return Err("larger than 1 MiB");
    }
    let font =
        Font::from_bytes(bytes, FontSettings::default()).map_err(|_| "not a TrueType font")?;
    // Every printable character but the space has ink; a cut or damaged file loses some.
    let ink = |b: u8| {
        font.lookup_glyph_index(char::from(b)) != 0 && font.metrics(char::from(b), SIZE).width > 0
    };
    if !(FIRST + 1..=LAST).all(ink) {
        return Err("lacks a printable ASCII character");
    }
    // A damaged header (a tiny unitsPerEm) still parses but blows glyphs up to megabytes each.
    if !(FIRST..=LAST).all(|b| fits(&font, b, SIZE)) {
        return Err("has a glyph over 4 em");
    }
    Ok(font)
}

/// Whether glyph `b` at `px` pixels is at most 4 em wide and high, so its coverage stays small.
fn fits(font: &Font, b: u8, px: f32) -> bool {
    let m = font.metrics(char::from(b), px);
    let most = (4.0 * px) as usize;
    m.width <= most && m.height <= most
}

impl Look {
    /// The two faces from their font files; an empty slice is a missing file.
    pub fn new(sans: &[u8], mono: &[u8]) -> Look {
        let (s, m) = (parse(sans), parse(mono));
        Look {
            why: [s.as_ref().err().copied(), m.as_ref().err().copied()],
            sans: s.ok(),
            mono: m.ok(),
            ..Look::default()
        }
    }

    /// Why each face (sans, mono) uses the 8x8 font; `None` for a face that loaded.
    pub fn fallback(&self) -> [Option<&'static str>; 2] {
        self.why
    }

    fn font(&self, face: Face) -> Option<&Font> {
        match face {
            Face::Sans => self.sans.as_ref(),
            Face::Mono => self.mono.as_ref(),
        }
    }

    /// The glyph of printable `b` in `face` at scale `k`, rasterized on first use.
    fn glyph(&mut self, face: Face, k: i64, b: u8) -> Option<&Glyph> {
        let font = match face {
            Face::Sans => &self.sans,
            Face::Mono => &self.mono,
        };
        let font = font.as_ref()?;
        let slot = usize::from(b - FIRST);
        let find = |sets: &[Set]| sets.iter().position(|s| s.face == face && s.k == k);
        let found = find(&self.sets);
        if found.is_none_or(|i| self.sets[i].glyphs[slot].is_none()) {
            if self.frozen {
                return None;
            }
            if !fits(font, b, SIZE * k as f32) {
                return None;
            }
            let (m, cov) = font.rasterize(char::from(b), SIZE * k as f32);
            let g = Glyph {
                x: i64::from(m.xmin),
                y: -(i64::from(m.ymin) + m.height as i64),
                w: m.width,
                adv: (m.advance_width * 64.0) as i64,
                cov,
            };
            // Past either bound the cache starts again empty.
            if found.is_none() && self.sets.len() >= SETS || self.bytes + g.cov.len() > BYTES {
                self.sets.clear();
                self.bytes = 0;
            }
            if find(&self.sets).is_none() {
                let mut glyphs = Vec::new();
                glyphs.resize_with(usize::from(LAST - FIRST + 1), || None);
                self.sets.push(Set { face, k, glyphs });
            }
            let i = find(&self.sets)?;
            self.bytes += g.cov.len();
            self.sets[i].glyphs[slot] = Some(g);
        }
        self.sets[find(&self.sets)?].glyphs[slot].as_ref()
    }

    /// Rasterizes every printable character of both faces and the corners of `radii` at scale
    /// `k` now, so that drawing them later only reads the cache. The kernel's window service
    /// draws in the timer tick, on a process's kernel stack. The rasterizers' frames overflowed
    /// it at 16 KiB and are unmeasured at today's 32 KiB. Afterwards nothing is rasterized: what
    /// was not warmed is left out.
    pub fn warm(&mut self, k: i64, radii: &[i64]) {
        for face in [Face::Sans, Face::Mono] {
            for b in FIRST..=LAST {
                self.glyph(face, k, b);
            }
        }
        for &r in radii {
            self.corner(r.clamp(0, RADIUS));
        }
        self.frozen = true;
    }

    /// The width of `s` in `face` in logical pixels.
    /// It reads the faces' metrics and rasterizes nothing, so it fits the timer tick's stack.
    pub fn width(&self, face: Face, s: &[u8]) -> i64 {
        let Some(font) = self.sans.as_ref().filter(|_| face == Face::Sans) else {
            return s.len() as i64 * CELL;
        };
        let adv =
            |b: u8| (font.metrics(char::from(printable(b)), SIZE).advance_width * 64.0) as i64;
        s.iter().map(|&b| adv(b)).sum::<i64>() / 64
    }

    /// Draws `s` in `face` on the line whose top is at `(x, y)`, in logical pixels of `k`
    /// target pixels each, up to `width` logical pixels: monospace in `CELL` cells, a glyph
    /// that would end past `width` and all after it left out. Returns the logical width drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        t: &mut impl Target,
        face: Face,
        (x, y): (i64, i64),
        k: i64,
        s: &[u8],
        width: i64,
        rgb: u32,
    ) -> i64 {
        if self.font(face).is_none() {
            let n = (width / CELL).clamp(0, s.len() as i64) as usize;
            bitmap(t, (x, y + (LINE - 8) / 2), k, &s[..n], rgb);
            return n as i64 * CELL;
        }
        let (limit, base) = ((x + width) * k * 64, (y + ASCENT) * k);
        let mut pen = x * k * 64;
        for &b in s {
            let Some(g) = self.glyph(face, k, printable(b)) else {
                break;
            };
            let (adv, pad) = match face {
                Face::Mono => (CELL * k * 64, (CELL * k * 64 - g.adv) / 2),
                Face::Sans => (g.adv, 0),
            };
            if pen + adv > limit {
                break;
            }
            let (gx, gy) = ((pen + pad) / 64 + g.x, base + g.y);
            for (row, line) in g.cov.chunks(g.w.max(1)).enumerate() {
                for (col, &a) in line.iter().enumerate() {
                    if a != 0 {
                        t.blend(gx + col as i64, gy + row as i64, rgb, a);
                    }
                }
            }
            pen += adv;
        }
        pen / 64 / k - x
    }

    /// The coverage of the top-left quarter of a circle of radius `r`, `r` by `r` bytes.
    fn corner(&mut self, r: i64) -> Option<&[u8]> {
        let i = match self.corners.iter().position(|c| c.0 == r) {
            Some(i) => i,
            None if self.frozen => return None,
            None => {
                if self.corners.len() >= CORNERS {
                    self.corners.clear();
                }
                let n = r as u32;
                let mut m = tiny_skia::Mask::new(2 * n, 2 * n)?;
                let rf = r as f32;
                let circle = tiny_skia::PathBuilder::from_circle(rf, rf, rf)?;
                let id = tiny_skia::Transform::identity();
                m.fill_path(&circle, tiny_skia::FillRule::Winding, true, id);
                let rows = m.data().chunks(2 * n as usize).take(n as usize);
                let quarter = rows.flat_map(|l| &l[..n as usize]).copied().collect();
                self.corners.push((r, quarter));
                self.corners.len() - 1
            }
        };
        Some(&self.corners[i].1)
    }

    /// Fills `(x, y, w, h)` with the corners of the top and the bottom edge rounded to radius
    /// `r` as asked, all in target pixels. A radius is cut to half the shorter side.
    #[allow(clippy::too_many_arguments)]
    pub fn round(
        &mut self,
        t: &mut impl Target,
        (x, y, w, h): (i64, i64, i64, i64),
        r: i64,
        rgb: u32,
        top: bool,
        bottom: bool,
    ) {
        let r = r.min(w / 2).min(h / 2).clamp(0, RADIUS);
        let Some(m) = (r > 0).then(|| self.corner(r)).flatten() else {
            return t.fill(x, y, w, h, rgb);
        };
        let (top, bottom) = (if top { r } else { 0 }, if bottom { r } else { 0 });
        t.fill(x, y + top, w, h - top - bottom, rgb);
        let rows = (0..top)
            .map(|i| (y + i, i))
            .chain((0..bottom).map(|i| (y + h - 1 - i, i)));
        for (py, i) in rows {
            t.fill(x + r, py, w - 2 * r, 1, rgb);
            for (j, &a) in m[(i * r) as usize..][..r as usize].iter().enumerate() {
                t.blend(x + j as i64, py, rgb, a);
                t.blend(x + w - 1 - j as i64, py, rgb, a);
            }
        }
    }
}

/// `b`, or `?` when it is not printable ASCII.
fn printable(b: u8) -> u8 {
    if (FIRST..=LAST).contains(&b) { b } else { b'?' }
}

/// `s` in the 8x8 font from `(x, y)`, logical pixels of `k` target pixels, a `CELL` each.
pub fn bitmap(t: &mut impl Target, (x, y): (i64, i64), k: i64, s: &[u8], rgb: u32) {
    for (i, &b) in s.iter().enumerate() {
        let g = FONT[usize::from(printable(b))];
        for row in 0..8 {
            for col in 0..8 {
                if g >> (row * 8 + col) & 1 != 0 {
                    let (px, py) = ((x + i as i64 * CELL + col) * k, (y + row) * k);
                    t.fill(px, py, k, k, rgb);
                }
            }
        }
    }
}

/// A soft shadow around `(x, y, w, h)`, in target pixels: `n` rings outside it, darker
/// nearer, the whole `dy` lower.
pub fn shadow(t: &mut impl Target, (x, y, w, h): (i64, i64, i64, i64), n: i64, dy: i64) {
    for i in 1..=n {
        let a = (70 * (n + 1 - i) * (n + 1 - i) / ((n + 1) * (n + 1))) as u8;
        let (x0, y0, x1, y1) = (x - i, y - i + dy, x + w + i - 1, y + h + i - 1 + dy);
        for px in x0..=x1 {
            t.blend(px, y0, 0, a);
            t.blend(px, y1, 0, a);
        }
        for py in y0 + 1..y1 {
            t.blend(x0, py, 0, a);
            t.blend(x1, py, 0, a);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use alloc::vec;

    pub const SANS: &[u8] = include_bytes!("../../tools/fonts/Sans.TTF");
    pub const MONO: &[u8] = include_bytes!("../../tools/fonts/Mono.TTF");

    /// A plain buffer of `0xRRGGBB` for the tests.
    pub struct Buf {
        pub w: i64,
        pub h: i64,
        pub px: Vec<u32>,
    }

    impl Buf {
        pub fn new(w: i64, h: i64, bg: u32) -> Buf {
            Buf {
                w,
                h,
                px: vec![bg; (w * h) as usize],
            }
        }
        fn at(&self, x: i64, y: i64) -> Option<usize> {
            (0..self.w).contains(&x).then_some(())?;
            (0..self.h)
                .contains(&y)
                .then_some((y * self.w + x) as usize)
        }
        /// The bounding box of the pixels that differ from `bg`, and their count.
        pub fn ink(&self, bg: u32) -> Option<((i64, i64, i64, i64), usize)> {
            let mut b: Option<(i64, i64, i64, i64)> = None;
            let mut n = 0;
            for y in 0..self.h {
                for x in 0..self.w {
                    if self.px[(y * self.w + x) as usize] != bg {
                        n += 1;
                        b = Some(b.map_or((x, y, x, y), |b| {
                            (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y))
                        }));
                    }
                }
            }
            b.map(|b| (b, n))
        }
    }

    impl Target for Buf {
        fn blend(&mut self, x: i64, y: i64, rgb: u32, a: u8) {
            if let Some(i) = self.at(x, y) {
                self.px[i] = mix(self.px[i], rgb, a);
            }
        }
        fn fill(&mut self, x: i64, y: i64, w: i64, h: i64, rgb: u32) {
            for py in y..y + h {
                for px in x..x + w {
                    if let Some(i) = self.at(px, py) {
                        self.px[i] = rgb;
                    }
                }
            }
        }
    }

    #[test]
    fn faces_load_and_fall_back() {
        let l = Look::new(SANS, MONO);
        assert_eq!(l.fallback(), [None, None]);
        // head.unitsPerEm cut from 2048 to 16: the file parses, but every glyph is 128 times
        // too big, megabytes of coverage each.
        let mut big = SANS.to_vec();
        let n = usize::from(u16::from_be_bytes([big[4], big[5]]));
        let head = (0..n)
            .map(|i| 12 + 16 * i)
            .find(|&r| &big[r..r + 4] == b"head")
            .unwrap();
        let at = u32::from_be_bytes(big[head + 8..head + 12].try_into().unwrap()) as usize + 18;
        assert_eq!(u16::from_be_bytes([big[at], big[at + 1]]), 2048);
        big[at..at + 2].copy_from_slice(&16u16.to_be_bytes());
        assert_eq!(
            Look::new(&big, MONO).fallback()[0],
            Some("has a glyph over 4 em")
        );
        let mut cut = SANS[..SANS.len() / 2].to_vec();
        cut[0] ^= 0xFF;
        let l = Look::new(&[], &cut);
        assert_eq!(l.fallback(), [Some("missing"), Some("not a TrueType font")]);
        let big = vec![0u8; FONT_MAX + 1];
        assert_eq!(
            Look::new(&big, MONO).fallback()[0],
            Some("larger than 1 MiB")
        );
    }

    /// Damaged font files, cut short or with bytes changed all over, never panic: each loads
    /// or falls back, and whatever loads draws.
    #[test]
    fn corrupt_fonts_do_not_panic() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for n in (0..SANS.len()).step_by(997) {
            let mut l = Look::new(&SANS[..n], &MONO[..n.min(MONO.len())]);
            l.text(
                &mut Buf::new(50, 20, 0),
                Face::Sans,
                (0, 0),
                1,
                b"Hamburg",
                50,
                1,
            );
        }
        assert!(Look::new(&SANS[..SANS.len() / 8], &[]).fallback()[0].is_some());
        for _ in 0..200 {
            let mut f = SANS.to_vec();
            for _ in 0..8 {
                let i = next() as usize % f.len();
                f[i] = next() as u8;
            }
            let mut l = Look::new(&f, &f);
            let mut b = Buf::new(200, 20, 0);
            l.text(
                &mut b,
                Face::Sans,
                (0, 0),
                1,
                b"Hamburgefonts 0123",
                200,
                0xFF_FFFF,
            );
            l.text(
                &mut b,
                Face::Mono,
                (0, 0),
                2,
                b"Hamburgefonts",
                200,
                0xFF_FFFF,
            );
        }
    }

    /// A known string: where its ink lies and how much of it there is, in both faces and at
    /// two scales, and the 8x8 fallback in the same cells.
    #[test]
    fn known_string_bounds_and_coverage() {
        let mut l = Look::new(SANS, MONO);
        for k in [1, 2] {
            let mut b = Buf::new(200 * k, LINE * k, 0);
            let w = l.text(
                &mut b,
                Face::Mono,
                (0, 0),
                k,
                b"Hello, desk",
                200,
                0xFF_FFFF,
            );
            assert_eq!(w, 11 * CELL);
            let ((x0, y0, x1, y1), n) = b.ink(0).unwrap();
            // Inside the cells and the line, the cap height above the baseline, the comma's
            // tail below it.
            assert!(x0 < 2 * k && x1 < 11 * CELL * k, "{k}: {x0}..{x1}");
            assert!(
                y0 >= k && y0 <= 4 * k && y1 > ASCENT * k && y1 < LINE * k,
                "{k}: {y0}..{y1}"
            );
            let full = b.px.iter().filter(|&&p| p == 0xFF_FFFF).count();
            let part = n - full;
            assert!(
                full > 20 * (k * k) as usize && part > 0,
                "{k}: {full} full, {part} partial"
            );
            assert!(n < (11 * CELL * LINE * k * k / 2) as usize);
            // The proportional face is narrower than the cells and also anti-aliased.
            let mut b = Buf::new(200 * k, LINE * k, 0);
            let w = l.text(
                &mut b,
                Face::Sans,
                (0, 0),
                k,
                b"Hello, desk",
                200,
                0xFF_FFFF,
            );
            assert!(w > 50 && w < 11 * CELL, "{w}");
            assert_eq!(w, l.width(Face::Sans, b"Hello, desk"));
            let ((_, _, x1, _), _) = b.ink(0).unwrap();
            assert!(x1 <= (w + 1) * k);
        }
        // The fallback draws the 8x8 glyphs, centred in the line.
        let mut f = Look::new(&[], &[]);
        let mut b = Buf::new(100, LINE, 0);
        assert_eq!(f.text(&mut b, Face::Sans, (0, 0), 1, b"A\x01", 100, 1), 16);
        let ((_, y0, x1, y1), _) = b.ink(0).unwrap();
        assert!(y0 >= 4 && y1 < 12 && x1 < 16);
        let mut q = Buf::new(100, LINE, 0);
        bitmap(&mut q, (0, 4), 1, b"A?", 1);
        assert_eq!(b.px, q.px, "a control byte is drawn as ?");
    }

    #[test]
    fn width_limit_and_cache_bound() {
        let mut l = Look::new(SANS, MONO);
        let mut b = Buf::new(100, LINE, 0);
        assert_eq!(
            l.text(&mut b, Face::Mono, (0, 0), 1, b"abcdefgh", 30, 1),
            3 * CELL
        );
        let ((_, _, x1, _), _) = b.ink(0).unwrap();
        assert!(x1 < 30);
        for k in 1..=8 {
            for face in [Face::Sans, Face::Mono] {
                let all: Vec<u8> = (FIRST..=LAST).collect();
                l.text(&mut Buf::new(1, 1, 0), face, (0, 0), k, &all, 1 << 20, 1);
                assert!(l.sets.len() <= SETS && l.bytes <= BYTES);
            }
        }
    }

    /// After `warm`, drawing at that scale rasterizes nothing more: at scale 8, the largest, both
    /// faces' sets fit the cache's bound together.
    #[test]
    fn warm_fills_the_cache() {
        let mut l = Look::new(SANS, MONO);
        l.warm(8, &[64, 32]);
        let (sets, bytes, corners) = (l.sets.len(), l.bytes, l.corners.len());
        assert_eq!((sets, corners), (2, 2));
        let all: Vec<u8> = (0..=255).collect();
        for face in [Face::Sans, Face::Mono] {
            l.text(&mut Buf::new(1, 1, 0), face, (0, 0), 8, &all, 1 << 20, 1);
        }
        l.round(&mut Buf::new(1, 1, 0), (0, 0, 200, 200), 64, 1, true, true);
        assert_eq!(
            (l.sets.len(), l.bytes, l.corners.len()),
            (sets, bytes, corners)
        );
        // What was not warmed is left out: another scale draws nothing, a radius is square.
        let mut b = Buf::new(40, 40, 0);
        assert_eq!(l.text(&mut b, Face::Sans, (0, 0), 2, b"A", 40, 1), 0);
        l.round(&mut b, (0, 0, 40, 40), 10, 7, true, true);
        assert_eq!((b.px[0], l.sets.len(), l.corners.len()), (7, sets, corners));
    }

    #[test]
    fn rounded_corners_and_shadow() {
        let mut l = Look::new(&[], &[]);
        let mut b = Buf::new(20, 20, 0);
        l.round(&mut b, (0, 0, 20, 20), 6, 0xFF_FFFF, true, false);
        assert_eq!(b.px[0], 0, "the corner is cut");
        assert_eq!(b.px[19 * 20], 0xFF_FFFF, "the bottom is square");
        assert_eq!(b.px[10 * 20 + 10], 0xFF_FFFF);
        let edge = b.px[20 + 2];
        assert!(
            edge != 0 && edge != 0xFF_FFFF,
            "the curve is anti-aliased: {edge:06x}"
        );
        assert!(l.corners.len() == 1);
        let mut b = Buf::new(20, 20, 0x80_8080);
        shadow(&mut b, (5, 5, 10, 10), 3, 1);
        assert_eq!(b.px[10 * 20 + 10], 0x80_8080, "the inside is left alone");
        assert!(b.px[16 * 20 + 10] < b.px[18 * 20 + 10], "darker nearer");
    }
}
