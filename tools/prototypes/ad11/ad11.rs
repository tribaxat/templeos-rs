//! AD11 host prototype: bounded 32-bit software surfaces, clipped rectangles, 8x8 text from the
//! kernel's font, and integer-scaled presentation onto a padded RGB or BGR frame buffer model.
//! Host only: it renders into owned `Vec<u8>` buffers and writes PPM files; it never touches a
//! real frame buffer or GOP. See docs/AD11-Display-Prototype.md for commands and limits.
//!
//!   rustc --edition 2021 --test tools/prototypes/ad11/ad11.rs -o target/ad11/ad11-test.exe
//!   rustc --edition 2021 -O tools/prototypes/ad11/ad11.rs -o target/ad11/ad11.exe
//!   target/ad11/ad11.exe target/ad11

// The kernel's 8x8 font (Kernel/FontStd.HC), shared rather than copied.
#[path = "../../../kernel/src/font.rs"]
mod font;

use font::FONT;

/// Largest width or height a surface may have.
const MAX_DIM: usize = 8192;
/// Largest pixel buffer, padding included: 64 MiB.
const MAX_BYTES: usize = 64 << 20;
/// Largest text and presentation scale.
const MAX_SCALE: usize = 8;
/// Value written into stride padding so that a stray write shows up.
const PAD: u8 = 0xA5;

/// Byte order of a 32-bit pixel, as UEFI's PixelRedGreenBlue/BlueGreenRedReserved8BitPerColor.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    Rgb,
    Bgr,
}

struct Surface {
    w: usize,
    h: usize,
    /// Pixels per line; at least `w`.
    stride: usize,
    order: Order,
    buf: Vec<u8>,
}

/// The clipped span `[lo, hi)` of `[pos, pos + len)` inside `[0, limit)`, or `None` when empty.
fn clip(pos: i64, len: i64, limit: usize) -> Option<(usize, usize)> {
    let lo = pos.max(0);
    let hi = pos.saturating_add(len.max(0)).min(limit as i64);
    (lo < hi).then_some((lo as usize, hi as usize))
}

impl Surface {
    /// Checks every size before allocating, so a rejected request allocates nothing.
    fn new(w: usize, h: usize, stride: usize, order: Order) -> Result<Self, &'static str> {
        if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || stride > MAX_DIM {
            return Err("dimension out of range");
        }
        if stride < w {
            return Err("stride below width");
        }
        let bytes = stride
            .checked_mul(h)
            .and_then(|n| n.checked_mul(4))
            .ok_or("size overflows")?;
        if bytes > MAX_BYTES {
            return Err("surface larger than the allocation limit");
        }
        let mut buf = Vec::new();
        buf.try_reserve_exact(bytes)
            .map_err(|_| "allocation failed")?;
        buf.resize(bytes, PAD);
        let mut s = Surface {
            w,
            h,
            stride,
            order,
            buf,
        };
        s.fill_rect(0, 0, w as i64, h as i64, [0, 0, 0]);
        Ok(s)
    }

    fn pixel(&self, rgb: [u8; 3]) -> [u8; 4] {
        let [r, g, b] = rgb;
        match self.order {
            Order::Rgb => [r, g, b, 0],
            Order::Bgr => [b, g, r, 0],
        }
    }

    fn get(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.stride + x) * 4;
        let p = &self.buf[i..i + 4];
        match self.order {
            Order::Rgb => [p[0], p[1], p[2]],
            Order::Bgr => [p[2], p[1], p[0]],
        }
    }

    /// Fills the part of the rectangle inside the surface; any position or size is accepted.
    fn fill_rect(&mut self, x: i64, y: i64, w: i64, h: i64, rgb: [u8; 3]) -> usize {
        let (Some((x0, x1)), Some((y0, y1))) = (clip(x, w, self.w), clip(y, h, self.h)) else {
            return 0;
        };
        let px = self.pixel(rgb);
        for row in y0..y1 {
            let line = &mut self.buf[(row * self.stride + x0) * 4..(row * self.stride + x1) * 4];
            for p in line.as_chunks_mut::<4>().0 {
                p.copy_from_slice(&px);
            }
        }
        (x1 - x0) * (y1 - y0)
    }

    /// Draws `text` with the 8x8 font scaled by `scale`; '\n' starts a new line. Characters
    /// outside printable ASCII are drawn as '?' and counted. Returns that count.
    fn draw_text(&mut self, x: i64, y: i64, scale: usize, text: &str, rgb: [u8; 3]) -> usize {
        assert!((1..=MAX_SCALE).contains(&scale), "text scale out of range");
        let step = 8 * scale as i64;
        let (mut cx, mut cy, mut fallback) = (x, y, 0);
        for ch in text.chars() {
            if ch == '\n' {
                (cx, cy) = (x, cy.saturating_add(step));
                continue;
            }
            let code = match ch {
                ' '..='~' => ch as usize,
                _ => {
                    fallback += 1;
                    b'?' as usize
                }
            };
            for (row, bits) in FONT[code].to_le_bytes().into_iter().enumerate() {
                for col in 0..8 {
                    if bits >> col & 1 != 0 {
                        let s = scale as i64;
                        let px = cx.saturating_add(col * s);
                        let py = cy.saturating_add(row as i64 * s);
                        self.fill_rect(px, py, s, s, rgb);
                    }
                }
            }
            cx = cx.saturating_add(step);
        }
        fallback
    }

    /// Copies `src` scaled by the largest whole factor that fits, centred, like kernel/src/console.rs.
    fn present(&mut self, src: &Surface) -> Result<usize, &'static str> {
        let scale = (self.w / src.w).min(self.h / src.h).min(MAX_SCALE);
        if scale == 0 {
            return Err("frame buffer smaller than the image");
        }
        let (left, top) = ((self.w - src.w * scale) / 2, (self.h - src.h * scale) / 2);
        for y in 0..src.h {
            for x in 0..src.w {
                let px = self.pixel(src.get(x, y));
                for dy in 0..scale {
                    let i = ((top + y * scale + dy) * self.stride + left + x * scale) * 4;
                    for p in self.buf[i..i + scale * 4].as_chunks_mut::<4>().0 {
                        p.copy_from_slice(&px);
                    }
                }
            }
        }
        Ok(scale)
    }

    /// The visible pixels as binary PPM, decoded through the surface's byte order.
    fn ppm(&self) -> Vec<u8> {
        let mut out = format!("P6\n{} {}\n255\n", self.w, self.h).into_bytes();
        for y in 0..self.h {
            for x in 0..self.w {
                out.extend_from_slice(&self.get(x, y));
            }
        }
        out
    }

    fn padding_intact(&self) -> bool {
        (0..self.h).all(|y| {
            self.buf[(y * self.stride + self.w) * 4..(y + 1) * self.stride * 4]
                .iter()
                .all(|&b| b == PAD)
        })
    }
}

/// 64-bit FNV-1a, enough to pin deterministic output without a dependency.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

/// The shared test scene: clipped rectangles and clipped text at the given text scale.
fn scene(s: &mut Surface, scale: usize) -> usize {
    let (w, h) = (s.w as i64, s.h as i64);
    s.fill_rect(0, 0, w, h, [0, 0, 170]);
    s.fill_rect(-40, -40, 120, 100, [255, 0, 0]);
    s.fill_rect(w - 60, h - 50, 200, 200, [0, 255, 0]);
    s.fill_rect(w + 10, 5, 50, 50, [255, 255, 255]);
    s.fill_rect(i64::MIN, i64::MIN, i64::MAX, i64::MAX, [0, 0, 0]);
    let mut fallback = s.draw_text(
        -12,
        70,
        scale,
        "Clipped left: TempleOS AD11",
        [255, 255, 85],
    );
    fallback += s.draw_text(
        16,
        70 + 12 * scale as i64,
        scale,
        "ASCII 0x20-0x7E\nfallback: \u{e9}\u{1}\u{4e2d}",
        [255, 255, 255],
    );
    fallback += s.draw_text(w - 40, h / 2, scale, "right edge", [85, 255, 255]);
    fallback
        + s.draw_text(
            8,
            h - 4 * scale as i64,
            scale,
            "bottom edge",
            [255, 85, 255],
        )
}

/// Each rendered case: name, buffer, and the stride-inclusive buffer hash and PPM hash.
fn render() -> Result<Vec<(String, Surface)>, &'static str> {
    let mut out = Vec::new();
    for (w, h, stride, order, scale) in [
        (640, 480, 640, Order::Rgb, 1),
        (640, 480, 640, Order::Bgr, 2),
        (1024, 768, 1056, Order::Bgr, 3),
    ] {
        let mut s = Surface::new(w, h, stride, order)?;
        scene(&mut s, scale);
        out.push((format!("scene-{w}x{h}-s{stride}-{order:?}-x{scale}"), s));
    }
    let mut image = Surface::new(640, 480, 640, Order::Rgb)?;
    scene(&mut image, 1);
    for (w, h, stride, order) in [
        (1280, 800, 1280, Order::Bgr),
        (1920, 1080, 1984, Order::Rgb),
        (2560, 1600, 2560, Order::Bgr),
    ] {
        let mut fb = Surface::new(w, h, stride, order)?;
        let scale = fb.present(&image)?;
        out.push((format!("present-{w}x{h}-s{stride}-{order:?}-x{scale}"), fb));
    }
    Ok(out)
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/ad11".into());
    std::fs::create_dir_all(&dir).expect("cannot create the output directory");
    let cases = render().expect("render failed");
    for (name, s) in &cases {
        let ppm = s.ppm();
        std::fs::write(format!("{dir}/{name}.ppm"), &ppm).expect("cannot write the PPM");
        println!(
            "{name} buf={:016x} ppm={:016x} padding={}",
            fnv(&s.buf),
            fnv(&ppm),
            if s.padding_intact() { "ok" } else { "BAD" }
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_order() {
        for (order, bytes) in [(Order::Rgb, [200, 20, 2, 0]), (Order::Bgr, [2, 20, 200, 0])] {
            let mut s = Surface::new(2, 1, 2, order).unwrap();
            s.fill_rect(0, 0, 1, 1, [200, 20, 2]);
            assert_eq!(s.buf[..4], bytes, "{order:?}");
            assert_eq!(s.get(0, 0), [200, 20, 2]);
            assert_eq!(s.ppm()[s.ppm().len() - 6..], [200, 20, 2, 0, 0, 0]);
        }
    }

    #[test]
    fn rejected_sizes_allocate_nothing() {
        let o = Order::Rgb;
        assert!(Surface::new(0, 1, 1, o).is_err());
        assert!(Surface::new(1, 0, 1, o).is_err());
        assert!(Surface::new(MAX_DIM + 1, 1, MAX_DIM + 1, o).is_err());
        assert!(Surface::new(1, usize::MAX, 1, o).is_err());
        assert!(Surface::new(10, 10, 9, o).is_err());
        assert!(Surface::new(1, 1, usize::MAX, o).is_err());
        // 8192 x 8192 x 4 = 256 MiB passes the dimension checks and fails the byte limit.
        assert_eq!(
            Surface::new(MAX_DIM, MAX_DIM, MAX_DIM, o).err(),
            Some("surface larger than the allocation limit")
        );
        // The largest accepted square: 4096 x 4096 x 4 = 64 MiB.
        assert_eq!(
            Surface::new(4096, 4096, 4096, o).unwrap().buf.len(),
            MAX_BYTES
        );
        assert!(Surface::new(4096, 4097, 4096, o).is_err());
    }

    #[test]
    fn clipping_and_padding() {
        let mut s = Surface::new(16, 8, 20, Order::Bgr).unwrap();
        assert_eq!(s.fill_rect(-10, -10, 15, 13, [1, 2, 3]), 5 * 3);
        assert_eq!(s.fill_rect(16, 0, 5, 5, [9, 9, 9]), 0);
        assert_eq!(s.fill_rect(0, -100, 16, 50, [9, 9, 9]), 0);
        assert_eq!(s.fill_rect(3, 3, -4, 2, [9, 9, 9]), 0);
        assert_eq!(s.fill_rect(i64::MAX - 1, 0, i64::MAX, 1, [9, 9, 9]), 0);
        assert_eq!(
            s.fill_rect(i64::MIN, i64::MIN, i64::MAX, i64::MAX, [9, 9, 9]),
            0
        );
        assert_eq!(s.fill_rect(10, 6, i64::MAX, i64::MAX, [7, 7, 7]), 6 * 2);
        assert_eq!(s.get(4, 2), [1, 2, 3]);
        assert_eq!(s.get(5, 2), [0, 0, 0]);
        assert_eq!(s.get(15, 7), [7, 7, 7]);
        assert!(s.padding_intact());
    }

    #[test]
    fn text_matches_font_and_clips() {
        let lit = |s: &Surface| {
            (0..s.h)
                .flat_map(|y| (0..s.w).map(move |x| (x, y)))
                .filter(|&(x, y)| s.get(x, y) != [0, 0, 0])
                .count()
        };
        let bits = FONT[b'A' as usize].count_ones() as usize;
        let mut s = Surface::new(8, 8, 8, Order::Rgb).unwrap();
        assert_eq!(s.draw_text(0, 0, 1, "A", [255, 255, 255]), 0);
        assert_eq!(lit(&s), bits);
        // Row 1 of 'A' is 0x66: columns 1, 2, 5 and 6, bit 0 leftmost.
        let row1: Vec<bool> = (0..8).map(|x| s.get(x, 1) != [0, 0, 0]).collect();
        assert_eq!(row1, [false, true, true, false, false, true, true, false]);

        let mut s = Surface::new(16, 16, 24, Order::Bgr).unwrap();
        s.draw_text(0, 0, 2, "A", [255, 255, 255]);
        assert_eq!(lit(&s), bits * 4);
        assert!(s.padding_intact());

        // Half the glyph lies left of the surface: only columns 4 to 7 survive.
        let mut s = Surface::new(8, 8, 8, Order::Rgb).unwrap();
        s.draw_text(-4, 0, 1, "A", [255, 255, 255]);
        let right: usize = FONT[b'A' as usize]
            .to_le_bytes()
            .iter()
            .map(|b| (b >> 4).count_ones() as usize)
            .sum();
        assert_eq!(lit(&s), right);
        assert_eq!(
            s.draw_text(i64::MAX - 3, i64::MIN, 8, "far\naway", [1, 1, 1]),
            0
        );
        assert_eq!(s.draw_text(0, 0, 1, "\u{e9}\u{1}\u{4e2d}\t", [1, 1, 1]), 4);
    }

    #[test]
    fn present_scales_and_centres() {
        let mut img = Surface::new(4, 3, 4, Order::Rgb).unwrap();
        img.fill_rect(0, 0, 1, 1, [255, 0, 0]);
        let mut fb = Surface::new(13, 10, 16, Order::Bgr).unwrap();
        assert_eq!(fb.present(&img), Ok(3));
        // Offsets (13 - 12) / 2 = 0 and (10 - 9) / 2 = 0; red block covers 3x3.
        assert_eq!(fb.get(2, 2), [255, 0, 0]);
        assert_eq!(fb.get(3, 2), [0, 0, 0]);
        assert_eq!(fb.buf[(2 * 16 + 2) * 4..][..4], [0, 0, 255, 0]);
        assert!(fb.padding_intact());
        let mut small = Surface::new(3, 3, 3, Order::Rgb).unwrap();
        assert!(small.present(&img).is_err());
    }

    #[test]
    fn golden_hashes() {
        // The same values `ad11.exe` prints; a change to any pixel or padding byte changes them.
        let want: &[(&str, u64, u64)] = &[
            (
                "scene-640x480-s640-Rgb-x1",
                0x6ef951f51f482fdf,
                0x7d28bb36d7ceb8f9,
            ),
            (
                "scene-640x480-s640-Bgr-x2",
                0xaa7f333f8284dcbd,
                0xd84862ac0ff21461,
            ),
            (
                "scene-1024x768-s1056-Bgr-x3",
                0x30673648062fc02b,
                0xb612a5339a823059,
            ),
            (
                "present-1280x800-s1280-Bgr-x1",
                0x117bed9c92717973,
                0x0bbd15d984a6d0c8,
            ),
            (
                "present-1920x1080-s1984-Rgb-x2",
                0xa4d601d83fbc40ed,
                0x001cb6a9f502cd5c,
            ),
            (
                "present-2560x1600-s2560-Bgr-x3",
                0x569f604474ad06fb,
                0x5bfeccf9c1b607b9,
            ),
        ];
        let cases = render().unwrap();
        assert_eq!(cases.len(), want.len());
        for ((name, s), &(n, buf, ppm)) in cases.iter().zip(want) {
            assert_eq!((name.as_str(), fnv(&s.buf), fnv(&s.ppm())), (n, buf, ppm));
            assert!(s.padding_intact(), "{name}");
        }
    }
}
