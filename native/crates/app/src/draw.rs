//! Marks on a picture (`ImageAnnotationOverlay`): what they are, which one a press erases, and the
//! picture with them painted on it. Everything is in the picture's own pixels.

use std::fmt::Write as _;
use std::sync::Arc;

/// A stroke is this wide on the screen, in points.
pub const STROKE: f32 = 4.0;
/// A label's letters are this high on the screen.
pub const LABEL: f32 = 20.0;
/// The largest side of the picture the marks are painted at.
const LARGEST: u32 = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Draw,
    Arrow,
    Text,
    Erase,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Stroke {
        points: Vec<[f32; 2]>,
        width: f32,
        color: [u8; 3],
    },
    /// The shaft from the first to the second point, and the two sides of its head.
    Arrow {
        from: [f32; 2],
        tip: [f32; 2],
        head: [[f32; 2]; 2],
        width: f32,
        color: [u8; 3],
    },
    /// `at` is the top left corner.
    Label {
        at: [f32; 2],
        size: f32,
        color: [u8; 3],
        /// Around the letters, so that they are read on anything.
        light_outline: bool,
        words: String,
    },
}

/// The arrow of a drag from one point to another, kept inside a picture of this size. None while
/// it is shorter than it is wide.
#[must_use]
pub fn arrow(
    from: [f32; 2],
    to: [f32; 2],
    width: f32,
    image: [f32; 2],
    color: [u8; 3],
) -> Option<Mark> {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let within = |delta: f32, start: f32, most: f32| {
        if delta == 0.0 {
            1.0
        } else {
            (if delta > 0.0 { most } else { 0.0 } - start) / delta
        }
    };
    let fraction = 1.0_f32
        .min(within(dx, from[0], image[0]))
        .min(within(dy, from[1], image[1]));
    let length = dx.hypot(dy) * fraction;
    if length < width {
        return None;
    }
    let tip = [from[0] + dx * fraction, from[1] + dy * fraction];
    let angle = dy.atan2(dx);
    let head = (width * 4.5).min(length * 0.65);
    let side = |angle: f32| [tip[0] - head * angle.cos(), tip[1] - head * angle.sin()];
    let spread = std::f32::consts::PI / 7.0;
    Some(Mark::Arrow {
        from,
        tip,
        head: [side(angle - spread), side(angle + spread)],
        width,
        color,
    })
}

/// How high and about how wide a label is.
#[must_use]
pub fn label_size(words: &str, size: f32) -> [f32; 2] {
    #[expect(clippy::cast_precision_loss, reason = "a label is short")]
    let letters = words.chars().count() as f32;
    [letters * size * 0.6, size * 1.2]
}

/// A label of these words near `at`, made to fit a picture of this size. None without words.
#[must_use]
pub fn label(
    words: &str,
    at: [f32; 2],
    size: f32,
    image: [f32; 2],
    color: [u8; 3],
    light_outline: bool,
) -> Option<Mark> {
    let words = words.trim();
    if words.is_empty() {
        return None;
    }
    let [wide, high] = label_size(words, size);
    let scale = 1.0_f32.min(image[0] / wide).min(image[1] / high);
    let (size, wide, high) = (size * scale, wide * scale, high * scale);
    Some(Mark::Label {
        at: [
            at[0].min(image[0] - wide).max(0.0),
            at[1].min(image[1] - high).max(0.0),
        ],
        size,
        color,
        light_outline,
        words: words.to_owned(),
    })
}

/// How far a point is from the line between two others.
fn distance(point: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let square = dx * dx + dy * dy;
    let along = if square == 0.0 {
        0.0
    } else {
        (((point[0] - a[0]) * dx + (point[1] - a[1]) * dy) / square).clamp(0.0, 1.0)
    };
    (point[0] - a[0] - along * dx).hypot(point[1] - a[1] - along * dy)
}

impl Mark {
    /// Whether a press at `point` erases it: a stroke and a label by the box around them, an
    /// arrow by its lines.
    #[must_use]
    pub fn hit(&self, point: [f32; 2]) -> bool {
        match self {
            Self::Stroke { points, width, .. } => {
                let half = width / 2.0;
                [0, 1].into_iter().all(|side| {
                    let all = points.iter().map(|one| one[side]);
                    let least = all.clone().fold(f32::MAX, f32::min);
                    let most = all.fold(f32::MIN, f32::max);
                    point[side] >= least - half && point[side] <= most + half
                })
            }
            Self::Arrow {
                from,
                tip,
                head,
                width,
                ..
            } => [(*from, *tip), (head[0], *tip), (head[1], *tip)]
                .into_iter()
                .any(|(a, b)| distance(point, a, b) <= *width),
            Self::Label {
                at, size, words, ..
            } => {
                let [wide, high] = label_size(words, *size);
                (at[0]..=at[0] + wide).contains(&point[0])
                    && (at[1]..=at[1] + high).contains(&point[1])
            }
        }
    }

    fn svg(&self, out: &mut String) {
        let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
        let line = |out: &mut String, points: &[[f32; 2]], width: f32, color: [u8; 3]| {
            let points: Vec<String> = { points.iter() }
                .map(|[x, y]| format!("{x:.1},{y:.1}"))
                .collect();
            let _ = write!(
                out,
                r#"<polyline points="{}" fill="none" stroke="{}" stroke-width="{width:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
                points.join(" "),
                hex(color),
            );
        };
        match self {
            Self::Stroke {
                points,
                width,
                color,
            } => line(out, points, *width, *color),
            Self::Arrow {
                from,
                tip,
                head,
                width,
                color,
            } => {
                line(out, &[*from, *tip], *width, *color);
                line(out, &[head[0], *tip, head[1]], *width, *color);
            }
            Self::Label {
                at,
                size,
                color,
                light_outline,
                words,
            } => {
                let words = words
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                let outline = if *light_outline {
                    r##"stroke="#ffffff" stroke-opacity="0.85""##
                } else {
                    r##"stroke="#000000" stroke-opacity="0.6""##
                };
                let (x, y) = (at[0], at[1] + size);
                let wide = size / 7.0;
                let text = |out: &mut String, paint: &str| {
                    let _ = write!(
                        out,
                        r#"<text x="{x:.1}" y="{y:.1}" font-size="{size:.1}" xml:space="preserve" {paint}>{words}</text>"#,
                    );
                };
                // The outline first, the letters over it.
                text(
                    out,
                    &format!(r#"fill="none" {outline} stroke-width="{wide:.2}""#),
                );
                text(out, &format!(r#"fill="{}""#, hex(*color)));
            }
        }
    }
}

/// The marks alone, as a drawing of the picture's size.
fn drawing(width: u32, height: u32, marks: &[Mark]) -> String {
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"#
    );
    for mark in marks {
        mark.svg(&mut svg);
    }
    svg.push_str("</svg>");
    svg
}

/// What the drawn picture is written as: its own kind where that can be written, else a PNG.
pub(crate) fn encode(file: &[u8], width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    match file {
        [0xFF, 0xD8, 0xFF, ..] => {
            let (pixels, _) = rgba.as_chunks::<4>();
            let rgb: Vec<u8> = { pixels.iter() }
                .flat_map(|&[red, green, blue, _]| [red, green, blue])
                .collect();
            rune::image::encode_jpeg_rgb8(width, height, &rgb, 92).ok()
        }
        [b'R', b'I', b'F', b'F', ..] => rune::image::encode_webp_lossless(width, height, rgba).ok(),
        _ => rune::image::encode_png_rgba8(width, height, rgba).ok(),
    }
}

/// The picture with the marks on it. None when it cannot be read or written again.
#[must_use]
pub fn flatten(file: &[u8], marks: &[Mark]) -> Option<Vec<u8>> {
    let limits = rune::image::ImageLimits::default();
    let info = rune::image::probe_raster(file, limits).ok()?;
    let [own_width, own_height] = info.upright_size.unwrap_or(info.encoded_size);
    let (width, height, mut rgba) =
        rune::image::raster_rgba_contain(file, LARGEST, LARGEST, limits).ok()?;
    if (width, height) != (own_width, own_height) {
        // The marks are in its own pixels: it is not made smaller behind the user's back.
        return None;
    }
    let svg = drawing(width, height, marks);
    let font = Arc::clone(rune_text_fonts::fonts::default_fonts::native_inter_bytes(2));
    let options = rune::SvgRasterOptions::new(width.max(height)).font_bytes(font);
    let (over_width, over_height, over) =
        rune::image::svg_rgba_with_options(svg.as_bytes(), &options).ok()?;
    if (over_width, over_height) != (width, height) {
        return None;
    }
    let (painted, _) = over.as_chunks::<4>();
    for (under, over) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(painted) {
        compose(under, *over);
    }
    encode(file, width, height, &rgba)
}

/// One pixel over another, both with straight alpha.
pub(crate) fn compose(under: &mut [u8; 4], over: [u8; 4]) {
    let top = u32::from(over[3]);
    if top == 0 {
        return;
    }
    let bottom = u32::from(under[3]) * (255 - top) / 255;
    let alpha = top + bottom;
    for channel in 0..3 {
        let mixed = u32::from(over[channel]) * top + u32::from(under[channel]) * bottom;
        under[channel] = u8::try_from(mixed / alpha).unwrap_or(u8::MAX);
    }
    under[3] = u8::try_from(alpha).unwrap_or(u8::MAX);
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 3] = [0xef, 0x44, 0x44];

    fn white() -> Vec<u8> {
        rune::image::encode_png_rgba8(100, 100, &vec![255; 100 * 100 * 4]).unwrap()
    }

    fn pixel(file: &[u8], x: usize, y: usize) -> [u8; 4] {
        let limits = rune::image::ImageLimits::default();
        let (width, _, rgba) = rune::image::raster_rgba_contain(file, 100, 100, limits).unwrap();
        let at = (y * width as usize + x) * 4;
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    }

    #[test]
    fn a_stroke_and_a_label_are_painted_on_the_picture_and_nothing_else_is() {
        let marks = [
            Mark::Stroke {
                points: vec![[10.0, 10.0], [90.0, 10.0]],
                width: 6.0,
                color: RED,
            },
            label("HH", [10.0, 40.0], 40.0, [100.0, 100.0], [0, 0, 0], true).unwrap(),
        ];
        let drawn = flatten(&white(), &marks).unwrap();
        assert_eq!(pixel(&drawn, 50, 10), [0xef, 0x44, 0x44, 255]);
        assert_eq!(pixel(&drawn, 50, 97), [255, 255, 255, 255]);
        let black = (10..60)
            .flat_map(|x| (45..85).map(move |y| (x, y)))
            .filter(|(x, y)| pixel(&drawn, *x, *y)[0] < 60)
            .count();
        assert!(black > 50, "the letters are there: {black}");
    }

    #[test]
    fn an_arrow_stays_in_the_picture_and_a_press_on_its_line_hits_it() {
        let made = arrow([10.0, 50.0], [200.0, 50.0], 4.0, [100.0, 100.0], RED).unwrap();
        let Mark::Arrow { tip, head, .. } = &made else {
            panic!("an arrow");
        };
        assert!((tip[0] - 100.0).abs() < 0.01 && (tip[1] - 50.0).abs() < 0.01);
        assert!(head[0][0] < tip[0] && head[0][1] != head[1][1]);
        assert!(made.hit([50.0, 52.0]));
        assert!(!made.hit([50.0, 80.0]));
        assert_eq!(
            arrow([10.0, 10.0], [11.0, 10.0], 4.0, [100.0, 100.0], RED),
            None
        );
    }

    #[test]
    fn a_label_is_kept_inside_and_one_without_words_is_none() {
        assert_eq!(
            label("  ", [0.0, 0.0], 20.0, [100.0, 100.0], RED, false),
            None
        );
        let made = label("far out", [99.0, 99.0], 20.0, [100.0, 100.0], RED, false).unwrap();
        let Mark::Label { at, size, .. } = made else {
            panic!("a label");
        };
        let [wide, high] = label_size("far out", size);
        assert!(at[0] + wide <= 100.01 && at[1] + high <= 100.01);
    }
}
