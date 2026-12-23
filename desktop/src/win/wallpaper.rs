//! The default wallpaper (GUI45): `docs/art/TempleOS-wallpaper.svg` drawn once, at the screen's
//! own resolution, with the D18 rasterizer. Coordinates are the picture's 1600 by 900 units; it
//! covers the screen and is cut equally at the two sides that do not fit (`xMidYMid slice`).
use alloc::vec::Vec;
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder,
    PathStroker, Pixmap, Point, Shader, SpreadMode, Stroke, Transform,
};

const W: f32 = 1600.0;
const H: f32 = 900.0;
/// Rows drawn at a time, so that only the finished picture needs a large buffer.
const BAND: usize = 32;
/// Bytes that must stay free beside the picture. The rasterizer and the rest of the kernel cannot
/// report an allocation that fails; they halt.
const SPARE: usize = 16 << 20;

const INK: u32 = 0x12_324A;
const WHITE: u32 = 0xFF_FFFF;

const BIRD: &str = "M-30 -6 Q-12 -16 0 4 Q12 -18 34 -12";
const BLADE: &str = "M0 -235 L14 -205 L16 120 L-16 120 L-14 -205 Z";
const GRIP: &str = "M-5 134 L5 134 Q9 134 9 138 L9 194 Q9 198 5 198 L-5 198 Q-9 198 -9 194
    L-9 138 Q-9 134 -5 134 Z";
const GUARD: &str = "M-56 114 Q-56 122 -46 122 L46 122 Q56 122 56 114 L60 134 Q60 138 54 138
    L-54 138 Q-60 138 -60 134 Z";
const CHAINS: &str = "M138 170 L106 250 M138 170 L170 250 M342 170 L310 250 M342 170 L374 250";
const BEAM: &str = "M126 172 L240 122 L354 172 Z";
const PANS: &str = "M98 250 L178 250 C178 259.94 160.09 268 138 268 C115.91 268 98 259.94 98 250 Z
    M302 250 L382 250 C382 259.94 364.09 268 342 268 C319.91 268 302 259.94 302 250 Z";
/// The word as outlines of DejaVu Sans Bold (tools/fonts/LICENSE-DejaVu.txt), 112 units high and
/// 640 wide.
const WORD: &str =
    "M456.5 418.4 L531.9 418.4 L531.9 434.3 L504.8 434.3 L504.8 500.0 L483.7 500.0 L483.7 434.3
    L456.5 434.3 Z M603.1 469.2 L603.1 474.8 L557.3 474.8 Q558.0 481.7 562.2 485.1 Q566.5 488.6
    574.2 488.6 Q580.4 488.6 586.8 486.7 Q593.3 484.9 600.2 481.2 L600.2 496.3 Q593.2 498.9 586.3
    500.2 Q579.3 501.6 572.4 501.6 Q555.7 501.6 546.5 493.1 Q537.3 484.7 537.3 469.4 Q537.3 454.4
    546.3 445.9 Q555.4 437.3 571.3 437.3 Q585.7 437.3 594.4 446.0 Q603.1 454.7 603.1 469.2 Z
    M582.9 462.7 Q582.9 457.1 579.7 453.7 Q576.4 450.3 571.2 450.3 Q565.5 450.3 561.9 453.5 Q558.4
    456.7 557.5 462.7 Z M674.7 448.9 Q678.4 443.2 683.6 440.3 Q688.7 437.3 694.8 437.3 Q705.4
    437.3 710.9 443.8 Q716.4 450.3 716.4 462.7 L716.4 500.0 L696.7 500.0 L696.7 468.1 Q696.8 467.4
    696.8 466.6 Q696.8 465.8 696.8 464.4 Q696.8 457.9 694.9 455.0 Q693.0 452.0 688.7 452.0 Q683.1
    452.0 680.1 456.6 Q677.1 461.2 677.0 469.9 L677.0 500.0 L657.3 500.0 L657.3 468.1 Q657.3 457.9
    655.5 455.0 Q653.8 452.0 649.3 452.0 Q643.6 452.0 640.6 456.7 Q637.5 461.3 637.5 469.9 L637.5
    500.0 L617.8 500.0 L617.8 438.8 L637.5 438.8 L637.5 447.7 Q641.1 442.5 645.8 439.9 Q650.5
    437.3 656.1 437.3 Q662.5 437.3 667.3 440.3 Q672.2 443.4 674.7 448.9 Z M754.3 491.1 L754.3
    523.3 L734.7 523.3 L734.7 438.8 L754.3 438.8 L754.3 447.7 Q758.3 442.4 763.3 439.8 Q768.2
    437.3 774.6 437.3 Q785.9 437.3 793.2 446.3 Q800.5 455.3 800.5 469.4 Q800.5 483.6 793.2 492.6
    Q785.9 501.6 774.6 501.6 Q768.2 501.6 763.3 499.0 Q758.3 496.5 754.3 491.1 Z M767.3 451.5
    Q761.0 451.5 757.7 456.1 Q754.3 460.7 754.3 469.4 Q754.3 478.1 757.7 482.7 Q761.0 487.4 767.3
    487.4 Q773.6 487.4 776.9 482.8 Q780.2 478.2 780.2 469.4 Q780.2 460.7 776.9 456.1 Q773.6 451.5
    767.3 451.5 Z M814.9 414.9 L834.5 414.9 L834.5 500.0 L814.9 500.0 Z M914.6 469.2 L914.6 474.8
    L868.7 474.8 Q869.5 481.7 873.7 485.1 Q878.0 488.6 885.7 488.6 Q891.8 488.6 898.3 486.7 Q904.8
    484.9 911.7 481.2 L911.7 496.3 Q904.7 498.9 897.8 500.2 Q890.8 501.6 883.9 501.6 Q867.2 501.6
    858.0 493.1 Q848.8 484.7 848.8 469.4 Q848.8 454.4 857.8 445.9 Q866.9 437.3 882.8 437.3 Q897.2
    437.3 905.9 446.0 Q914.6 454.7 914.6 469.2 Z M894.4 462.7 Q894.4 457.1 891.2 453.7 Q887.9
    450.3 882.6 450.3 Q877.0 450.3 873.4 453.5 Q869.8 456.7 869.0 462.7 Z M967.6 432.1 Q958.0
    432.1 952.7 439.2 Q947.3 446.4 947.3 459.3 Q947.3 472.1 952.7 479.2 Q958.0 486.3 967.6 486.3
    Q977.3 486.3 982.6 479.2 Q987.9 472.1 987.9 459.3 Q987.9 446.4 982.6 439.2 Q977.3 432.1 967.6
    432.1 Z M967.6 416.9 Q987.3 416.9 998.5 428.1 Q1009.6 439.4 1009.6 459.3 Q1009.6 479.1 998.5
    490.3 Q987.3 501.6 967.6 501.6 Q947.9 501.6 936.8 490.3 Q925.6 479.1 925.6 459.3 Q925.6 439.4
    936.8 428.1 Q947.9 416.9 967.6 416.9 Z M1082.4 420.9 L1082.4 438.2 Q1075.7 435.2 1069.3 433.7
    Q1062.9 432.1 1057.2 432.1 Q1049.6 432.1 1046.0 434.2 Q1042.4 436.3 1042.4 440.7 Q1042.4 443.9
    1044.9 445.8 Q1047.3 447.6 1053.7 448.9 L1062.7 450.7 Q1076.3 453.5 1082.0 459.0 Q1087.8 464.6
    1087.8 474.9 Q1087.8 488.4 1079.8 495.0 Q1071.8 501.6 1055.3 501.6 Q1047.5 501.6 1039.7 500.1
    Q1031.9 498.6 1024.0 495.7 L1024.0 478.0 Q1031.9 482.1 1039.2 484.2 Q1046.5 486.3 1053.3 486.3
    Q1060.1 486.3 1063.8 484.0 Q1067.5 481.7 1067.5 477.5 Q1067.5 473.6 1065.0 471.6 Q1062.5 469.5
    1055.1 467.8 L1046.9 466.0 Q1034.6 463.4 1029.0 457.7 Q1023.3 451.9 1023.3 442.2 Q1023.3 430.0
    1031.2 423.4 Q1039.1 416.9 1053.9 416.9 Q1060.6 416.9 1067.7 417.9 Q1074.8 418.9 1082.4 420.9
    Z";

/// The paths written above: absolute `M`, `L`, `Q`, `C` and `Z`, numbers split by white space.
fn path(text: &str) -> Option<Path> {
    let mut b = PathBuilder::new();
    let mut words = text.split_ascii_whitespace();
    while let Some(first) = words.next() {
        if first == "Z" {
            b.close();
            continue;
        }
        let (op, rest) = first.split_at_checked(1)?;
        let len = match op {
            "M" | "L" => 2,
            "Q" => 4,
            "C" => 6,
            _ => return None,
        };
        let mut n = [0f32; 6];
        n[0] = rest.parse().ok()?;
        for v in &mut n[1..len] {
            *v = words.next()?.parse().ok()?;
        }
        match op {
            "M" => b.move_to(n[0], n[1]),
            "L" => b.line_to(n[0], n[1]),
            "Q" => b.quad_to(n[0], n[1], n[2], n[3]),
            _ => b.cubic_to(n[0], n[1], n[2], n[3], n[4], n[5]),
        }
    }
    b.finish()
}

fn color(rgb: u32, alpha: u8) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color::from_rgba8(r, g, b, alpha)
}

fn solid(rgb: u32) -> Shader<'static> {
    Shader::SolidColor(color(rgb, 255))
}

/// A gradient from `from` to `to` through the given `(offset, colour)` stops.
fn linear(from: (f32, f32), to: (f32, f32), stops: &[(f32, u32)]) -> Option<Shader<'static>> {
    let stops = stops
        .iter()
        .map(|&(at, rgb)| GradientStop::new(at, color(rgb, 255)))
        .collect();
    LinearGradient::new(
        Point::from_xy(from.0, from.1),
        Point::from_xy(to.0, to.1),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    )
}

/// Gold from `top` to `bottom`.
fn gold(top: f32, bottom: f32) -> Option<Shader<'static>> {
    let stops = [(0.0, 0xFF_E066), (1.0, 0xE8_A91C)];
    linear((0.0, top), (0.0, bottom), &stops)
}

struct Shape {
    path: Path,
    paint: Paint<'static>,
    at: Transform,
}

/// Draws the sky behind the shapes into `line`, row `y` of a screen of `w` by `h` pixels: a gradient
/// from `0x1596C8` to `0x7FE6F3` and a glow, an ellipse around (800, 405) that is 35 % white in the
/// middle and nothing at its edge. In integers, 65536 for 1: the kernel's floating point runs in
/// software and takes a second for a large screen.
fn sky(line: &mut [u8], y: i64, w: i64, h: i64) {
    const ONE: i64 = 65536;
    // The picture is `num / den` times its size on the screen, and its centre is the screen's.
    let (num, den) = if w * 900 >= h * 1600 {
        (w, 1600)
    } else {
        (h, 900)
    };
    let from_centre = |at: i64, len: i64| (2 * at + 1 - len) * den * ONE / (2 * num);
    let y = from_centre(y, h);
    let t = (y / 900 + ONE / 2).clamp(0, ONE);
    let color = [(21, 127), (150, 230), (200, 243)].map(|(a, b)| a * ONE + (b - a) * t);
    let dy = (y + 45 * ONE) / 450;
    for (x, px) in (0..w).zip(line.as_chunks_mut::<4>().0) {
        let dx = from_centre(x, w) / 800;
        let glow = (ONE - (dx * dx + dy * dy).isqrt()).max(0) * 89 / 255;
        let [r, g, b] = color.map(|c| {
            let c = c + (255 * ONE - c) * glow / ONE;
            u8::try_from((c + ONE / 2) / ONE).unwrap_or(u8::MAX)
        });
        *px = [r, g, b, 255];
    }
}

/// The picture's shapes from back to front, for a screen that shows it `k` times its size. A line of the
/// given width becomes the outline to fill here, once and not for each band.
fn shapes(k: f32) -> Option<Vec<Shape>> {
    let mut out = Vec::new();
    let mut add = |path: Path, shader: Shader<'static>, width: Option<f32>, at: Transform| {
        let path = match width {
            Some(width) => {
                let stroke = Stroke {
                    width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                path.stroke(&stroke, k * PathStroker::compute_resolution_scale(&at))?
            }
            None => path,
        };
        out.push(Shape {
            path,
            paint: Paint {
                shader,
                ..Paint::default()
            },
            at,
        });
        Some(())
    };
    let id = Transform::identity();
    for (x, y, scale, turn) in [
        (470.0, 190.0, 1.0, -12.0),
        (540.0, 250.0, 0.8, 8.0),
        (620.0, 205.0, 0.9, -4.0),
        (585.0, 360.0, 0.55, 10.0),
        (690.0, 345.0, 0.5, -8.0),
    ] {
        let at = Transform::from_translate(x, y)
            .pre_scale(scale, scale)
            .pre_rotate(turn);
        add(path(BIRD)?, solid(WHITE), Some(6.0), at)?;
    }
    let emblem = Transform::from_translate(416.0, 66.0).pre_scale(1.5, 1.5);
    let sword = emblem.pre_translate(256.0, 256.0).pre_rotate(37.0);
    // Light on one half of the blade, shade on the other.
    let halves = [(0.5, WHITE), (0.5, 0xC3_CDD8)];
    let steel = linear((-16.0, 0.0), (16.0, 0.0), &halves)?;
    add(path(BLADE)?, steel, None, sword)?;
    add(path(GRIP)?, solid(0x9A_A6B5), None, sword)?;
    add(path(GUARD)?, gold(114.0, 138.0)?, None, sword)?;
    let pommel = PathBuilder::from_circle(0.0, 208.0, 13.0)?;
    add(pommel, gold(195.0, 221.0)?, None, sword)?;
    add(path(CHAINS)?, solid(INK), Some(2.5), emblem)?;
    let beam = path(BEAM)?;
    add(beam.clone(), gold(122.0, 172.0)?, None, emblem)?;
    add(beam, gold(122.0, 172.0)?, Some(8.0), emblem)?;
    add(path(PANS)?, gold(250.0, 268.0)?, None, emblem)?;
    let word = path(WORD)?;
    add(word.clone(), solid(INK), Some(10.0), id)?;
    add(word, gold(396.0, 526.4)?, None, id)?;
    Some(out)
}

/// The picture for a screen of `w` by `h` pixels, `0xRRGGBB` a pixel. `None` for a size without
/// pixels or when the memory for it and `SPARE` is not there; the desk then keeps its gradient.
pub fn render(w: usize, h: usize) -> Option<Vec<u32>> {
    let len = w.checked_mul(h).filter(|&n| n > 0)?;
    let mut out = Vec::new();
    out.try_reserve_exact(len).ok()?;
    // Freed at once. `black_box` keeps the compiler from dropping an allocation nothing uses.
    let mut spare = Vec::<u8>::new();
    spare.try_reserve_exact(SPARE).ok()?;
    drop(core::hint::black_box(spare));
    let mut band = Pixmap::new(u32::try_from(w).ok()?, u32::try_from(BAND).ok()?)?;
    let (fw, fh) = (w as f32, h as f32);
    let k = (fw / W).max(fh / H);
    let shapes = shapes(k)?;
    let (left, over) = ((fw - W * k) / 2.0, (fh - H * k) / 2.0);
    for top in (0..h).step_by(BAND) {
        for (y, line) in (top..).zip(band.data_mut().chunks_exact_mut(4 * w)) {
            sky(line, y as i64, w as i64, h as i64);
        }
        let place = Transform::from_translate(left, over - top as f32).pre_scale(k, k);
        for s in &shapes {
            let at = place.pre_concat(s.at);
            let area = s.path.bounds().transform(at)?;
            if area.bottom() >= 0.0 && area.top() <= BAND as f32 {
                band.fill_path(&s.path, &s.paint, FillRule::Winding, at, None);
            }
        }
        // The sky is opaque and covers the band, so the colours need no division by alpha.
        let rows = BAND.min(h - top);
        out.extend(
            band.pixels()[..rows * w]
                .iter()
                .map(|p| u32::from_be_bytes([0, p.red(), p.green(), p.blue()])),
        );
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_every_screen_shape() {
        // Wide, tall, the picture's own shape, and smaller than one band.
        for (w, h) in [(1280, 800), (600, 800), (800, 450), (37, 5)] {
            let px = render(w, h).unwrap();
            assert_eq!(px.len(), w * h);
            // The sky reaches each corner: more blue than red, lighter at the bottom.
            let (top, end) = (px[0], px[w * h - 1]);
            for p in [top, px[w - 1], px[w * (h - 1)], end] {
                assert!(p & 0xFF > p >> 16, "{p:06x}");
            }
            assert!(end >> 16 > top >> 16);
        }
        assert!(render(0, 800).is_none());
        assert!(render(usize::MAX, 2).is_none());
    }

    #[test]
    fn draws_the_emblem_and_the_word() {
        let px = render(1600, 900).unwrap();
        let at = |x: usize, y: usize| px[y * 1600 + x];
        // The stem of the T is gold and its outline ink.
        let t = at(494, 450);
        assert!(t >> 16 > 0xE0 && t & 0xFF < 0x70, "{t:06x}");
        assert_eq!(at(481, 460), INK);
        // The edge of a band leaves no seam in the sky.
        for y in (BAND..900).step_by(BAND) {
            let (a, b) = (at(5, y - 1) >> 8 & 0xFF, at(5, y) >> 8 & 0xFF);
            assert!(a.abs_diff(b) <= 1, "row {y}");
        }
    }

    #[test]
    fn refuses_unknown_path_text() {
        for bad in ["A1 2", "M1", "Mx 2", "L1 2 3", "é"] {
            assert!(path(bad).is_none(), "{bad}");
        }
    }

    /// Writes the picture as a PPM, to compare it with the SVG in a browser:
    /// `WALLPAPER_PPM=<file> cargo test -p desktop write_ppm -- --ignored`.
    #[test]
    #[ignore = "writes a file"]
    fn write_ppm() {
        extern crate std;
        let mut out = b"P6 1600 900 255 ".to_vec();
        for p in render(1600, 900).unwrap() {
            out.extend(&p.to_be_bytes()[1..]);
        }
        std::fs::write(std::env::var("WALLPAPER_PPM").unwrap(), out).unwrap();
    }
}
