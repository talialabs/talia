//! Painting a recording's marks on its pictures: the pointers, the ring at a press and the key,
//! with the sizes and colours of `RecordingCursor.ts` and `recordingCompositor.ts`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use rune::Color;
use talia_native_client::browser_record::Stamp;
use talia_native_client::browser_record::input::{LETTERS, Mark, badge};

/// Sprites kept: a ring's differ from picture to picture.
const KEPT: usize = 64;

/// A drawing, ready to be laid on a picture.
struct Sprite {
    width: u32,
    rgba: Vec<u8>,
}

#[derive(Default)]
struct Painter {
    /// By the drawing's words.
    drawn: HashMap<String, Arc<Sprite>>,
    /// How far the ink of a key's letters reaches, by the words and their size.
    words: HashMap<String, (f64, f64)>,
}

/// A colour as SVG writes it.
fn hex(color: Color) -> String {
    let byte = |linear: f32| {
        // Colours are linear here; SVG's are sRGB.
        let linear = linear.clamp(0.0, 1.0);
        let encoded = if linear <= 0.003_130_8 {
            linear * 12.92
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0).round() as u8
    };
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(color.r),
        byte(color.g),
        byte(color.b)
    )
}

fn escaped(words: &str) -> String {
    words
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn svg(width: u32, height: u32, body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">{body}</svg>"#
    )
}

fn raster(svg: &str, max_side: u32) -> Option<Sprite> {
    let font = Arc::clone(rune_text_fonts::fonts::default_fonts::native_inter_bytes(1));
    let options = rune::SvgRasterOptions::new(max_side).font_bytes(font);
    let (width, _, rgba) = rune::image::svg_rgba_with_options(svg.as_bytes(), &options).ok()?;
    Some(Sprite { width, rgba })
}

/// Lays a sprite on the picture with its left top corner at a whole pixel, cut at the edges.
fn lay(under: &mut [u8], size: (u32, u32), sprite: &Sprite, (left, top): (i64, i64)) {
    let (width, height) = (i64::from(size.0), i64::from(size.1));
    let (pixels, _) = sprite.rgba.as_chunks::<4>();
    let (under, _) = under.as_chunks_mut::<4>();
    for (row, line) in pixels.chunks(sprite.width.max(1) as usize).enumerate() {
        let y = top + row as i64;
        if y < 0 || y >= height {
            continue;
        }
        for (column, over) in line.iter().enumerate() {
            let x = left + column as i64;
            if x < 0 || x >= width {
                continue;
            }
            if let Some(under) = under.get_mut((y * width + x) as usize) {
                crate::draw::compose(under, *over);
            }
        }
    }
}

impl Painter {
    /// Draws `body` on a sheet this large and lays it with its corner at `corner`, which need not
    /// be a whole pixel.
    fn put(
        &mut self,
        under: &mut [u8],
        size: (u32, u32),
        corner: (f64, f64),
        sheet: (f64, f64),
        body: &str,
    ) {
        let (left, top) = (corner.0.floor(), corner.1.floor());
        let (width, height) = (
            (sheet.0.ceil() as u32).saturating_add(1),
            (sheet.1.ceil() as u32).saturating_add(1),
        );
        let drawing = svg(
            width,
            height,
            &format!(
                r#"<g transform="translate({:.2} {:.2})">{body}</g>"#,
                corner.0 - left,
                corner.1 - top
            ),
        );
        let sprite = match self.drawn.get(&drawing) {
            Some(sprite) => Arc::clone(sprite),
            None => {
                let Some(sprite) = raster(&drawing, width.max(height)) else {
                    return;
                };
                let sprite = Arc::new(sprite);
                if self.drawn.len() >= KEPT {
                    self.drawn.clear();
                }
                self.drawn.insert(drawing, Arc::clone(&sprite));
                sprite
            }
        };
        lay(under, size, &sprite, (left as i64, top as i64));
    }

    /// Where the ink of these letters begins and ends, drawn from 0.
    fn measure(&mut self, words: &str, letters: f64) -> (f64, f64) {
        let key = format!("{letters:.2} {words}");
        if let Some(ink) = self.words.get(&key) {
            return *ink;
        }
        let room = (letters * (words.chars().count() as f64 * 1.2 + 2.0)).ceil() as u32;
        let high = (letters * 2.0).ceil() as u32;
        let drawing = svg(
            room,
            high,
            &format!(
                r##"<text x="{letters:.2}" y="{:.2}" font-size="{letters:.2}" font-weight="500" xml:space="preserve" fill="#fff">{}</text>"##,
                letters * 1.4,
                escaped(words)
            ),
        );
        let (mut from, mut to) = (f64::MAX, 0.0_f64);
        if let Some(sprite) = raster(&drawing, room.max(high)) {
            let (pixels, _) = sprite.rgba.as_chunks::<4>();
            for (at, pixel) in pixels.iter().enumerate() {
                if pixel[3] > 40 {
                    let x = (at % sprite.width.max(1) as usize) as f64;
                    from = from.min(x);
                    to = to.max(x + 1.0);
                }
            }
        }
        let ink = if to > from {
            (from - letters, to - letters)
        } else {
            (0.0, 0.0)
        };
        if self.words.len() >= KEPT {
            self.words.clear();
        }
        self.words.insert(key, ink);
        ink
    }

    fn mark(&mut self, under: &mut [u8], size: (u32, u32), mark: &Mark, colors: &(String, String)) {
        let (primary, background) = colors;
        match mark {
            Mark::Cursor { at, scale } => {
                let body = format!(
                    r#"<path transform="scale({scale:.4})" d="M1 1v18l4-4 4 8 3-1.5-4-8H15Z" fill="black" stroke="white" stroke-width="1.5" stroke-linejoin="round"/>"#
                );
                self.put(under, size, *at, (17.0 * scale, 25.0 * scale), &body);
            }
            Mark::Agent { at, scale, opacity } => {
                const ARROW: &str = "M4.037 4.688a.495.495 0 0 1 .651-.651l16 6.5a.5.5 0 0 1-.063.947l-6.124 1.58a2 2 0 0 0-1.438 1.435l-1.579 6.126a.5.5 0 0 1-.947.063z";
                // A box of 20 points holds a drawing of 24, moved two points up and left; round
                // it is room for that and for the shadow.
                let inner = 20.0 / 24.0;
                let body = format!(
                    r#"<g opacity="{opacity:.3}" transform="scale({scale:.4}) translate(4 4) translate(-2 -2) scale({inner:.5})"><path d="{ARROW}" transform="translate(0 1.2)" fill="black" fill-opacity="0.2" stroke="black" stroke-opacity="0.2" stroke-width="3" stroke-linejoin="round"/><path d="{ARROW}" fill="{background}" stroke="{primary}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></g>"#
                );
                let corner = (at.0 - 4.0 * scale, at.1 - 4.0 * scale);
                self.put(under, size, corner, (28.0 * scale, 28.0 * scale), &body);
            }
            Mark::Ring {
                center,
                radius,
                line,
                opacity,
            } => {
                let (rx, ry) = *radius;
                let (wide, high) = (rx + line, ry + line);
                let body = format!(
                    r#"<ellipse cx="{wide:.2}" cy="{high:.2}" rx="{rx:.2}" ry="{ry:.2}" fill="{primary}" fill-opacity="{:.3}" stroke="{primary}" stroke-opacity="{opacity:.3}" stroke-width="{line:.2}"/>"#,
                    opacity * 0.15
                );
                let corner = (center.0 - wide, center.1 - high);
                self.put(under, size, corner, (2.0 * wide, 2.0 * high), &body);
            }
            Mark::Key { label, scale } => {
                let letters = LETTERS * scale;
                let (from, to) = self.measure(label, letters);
                let [left, top, wide, high, corner] = badge(size, *scale, to - from);
                if wide <= 0.0 {
                    return;
                }
                // Letters that are too wide are pressed together, as a canvas does.
                let room = wide - 24.0 * scale;
                let press = (room / (to - from).max(1.0)).min(1.0);
                let x = wide / 2.0 - (from + to) / 2.0 * press;
                let y = high / 2.0 + letters * 0.36;
                let body = format!(
                    r##"<rect x="0" y="0" width="{wide:.2}" height="{high:.2}" rx="{corner:.2}" fill="#202022" fill-opacity="0.86"/><text transform="translate({x:.2} {y:.2}) scale({press:.4} 1)" font-size="{letters:.2}" font-weight="500" xml:space="preserve" fill="#fff">{}</text>"##,
                    escaped(label)
                );
                self.put(under, size, (left, top), (wide, high), &body);
            }
        }
    }
}

/// Paints with these colours: the theme's primary one and its background.
#[must_use]
pub fn stamp(primary: Color, background: Color) -> Stamp {
    let colors = (hex(primary), hex(background));
    let painter = Mutex::new(Painter::default());
    Arc::new(move |rgba: &mut [u8], size: (u32, u32), marks: &[Mark]| {
        let mut painter = painter.lock().unwrap_or_else(PoisonError::into_inner);
        for mark in marks {
            painter.mark(rgba, size, mark, &colors);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (400, 300);

    fn painted(marks: &[Mark]) -> Vec<u8> {
        let mut rgba = vec![255; (SIZE.0 * SIZE.1 * 4) as usize];
        let stamp = stamp(Color::srgb_u8(0x25, 0x63, 0xeb), Color::WHITE);
        stamp(&mut rgba, SIZE, marks);
        rgba
    }

    fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
        let at = ((y * SIZE.0 + x) * 4) as usize;
        [rgba[at], rgba[at + 1], rgba[at + 2]]
    }

    #[test]
    fn the_pointers_the_ring_and_the_key_are_where_they_are_said_to_be() {
        let picture = painted(&[
            Mark::Cursor {
                at: (20.0, 20.0),
                scale: 2.0,
            },
            Mark::Agent {
                at: (100.0, 30.0),
                scale: 2.0,
                opacity: 1.0,
            },
            Mark::Ring {
                center: (250.0, 80.0),
                radius: (40.0, 40.0),
                line: 4.0,
                opacity: 0.9,
            },
            Mark::Key {
                label: "Ctrl + ⌫".into(),
                scale: 2.0,
            },
        ]);
        // Inside the black arrow, and inside the agent's white one by its blue edge.
        assert!(pixel(&picture, 26, 34).iter().all(|one| *one < 60));
        let blue = |[red, _, blue]: [u8; 3]| blue > 150 && red < 120;
        let near = (96..130).flat_map(|x| (26..60).map(move |y| (x, y)));
        assert!(near.filter(|(x, y)| blue(pixel(&picture, *x, *y))).count() > 20);
        // The ring: its edge is blue, its middle barely.
        assert!(
            blue(pixel(&picture, 210, 80)),
            "{:?}",
            pixel(&picture, 210, 80)
        );
        let middle = pixel(&picture, 250, 80);
        assert!(middle[0] > 200 && middle[0] < 250, "{middle:?}");
        // The key's box stands 48 pixels above the bottom, dark, with white letters.
        assert!(pixel(&picture, 200, 150) == [255; 3]);
        let inside = (150..250).flat_map(|x| (145..252).map(move |y| (x, y)));
        let (mut dark, mut white) = (0, 0);
        for (x, y) in inside {
            let [red, ..] = pixel(&picture, x, y);
            dark += u32::from(red < 80);
            white += u32::from(red > 230 && (185..235).contains(&y));
        }
        assert!(dark > 3_000 && white > 100, "{dark} {white}");
        assert_eq!(pixel(&picture, 200, 260), [255; 3]);
        if let Some(to) = std::env::var_os("TALIA_MARKS_PICTURE") {
            let file = rune::image::encode_png_rgba8(SIZE.0, SIZE.1, &picture).unwrap();
            std::fs::write(to, file).unwrap();
        }
    }

    #[test]
    fn marks_over_the_edge_are_cut_off() {
        let picture = painted(&[
            Mark::Cursor {
                at: (399.0, 299.0),
                scale: 2.0,
            },
            Mark::Ring {
                center: (-5.0, -5.0),
                radius: (40.0, 40.0),
                line: 4.0,
                opacity: 0.9,
            },
            Mark::Key {
                label: "x".repeat(200),
                scale: 2.0,
            },
        ]);
        assert_eq!(picture.len(), (SIZE.0 * SIZE.1 * 4) as usize);
    }
}
