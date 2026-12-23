//! A project's mark as a picture, for where only a picture can stand (the pill of a thread link):
//! the sidebar's two letters on a tile of the project's colour, or the drawing that was chosen.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use rune::{Color, Icon, Pixels, SvgRasterOptions};

/// The side of the tile and the width of a letter's cell in `assets/letters/letters.png`.
const SIDE: usize = 28;
const CELL: usize = 9;
const RADIUS: f32 = 7.0;
/// How strong the tile is under its letters, as the sidebar's.
const TILE: f32 = 0.14;

/// The cells' coverage, row by row, and the width of a row.
fn letters() -> Option<&'static (Vec<u8>, usize)> {
    static LETTERS: OnceLock<Option<(Vec<u8>, usize)>> = OnceLock::new();
    LETTERS
        .get_or_init(|| {
            let png = include_bytes!("../assets/letters/letters.png");
            let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
            decoder.set_transformations(png::Transformations::normalize_to_color8());
            let mut reader = decoder.read_info().ok()?;
            let mut rgba = vec![0; reader.output_buffer_size()?];
            let frame = reader.next_frame(&mut rgba).ok()?;
            let alpha = rgba.as_chunks::<4>().0.iter().map(|pixel| pixel[3]);
            (frame.color_type == png::ColorType::Rgba)
                .then(|| (alpha.collect(), frame.width as usize))
        })
        .as_ref()
}

/// Where the cell of `letter` starts; only A to Z and the digits are drawn.
fn cell(letter: char) -> Option<usize> {
    let index = match letter {
        'A'..='Z' => u32::from(letter) - u32::from('A'),
        '0'..='9' => u32::from(letter) - u32::from('0') + 26,
        _ => return None,
    };
    Some(index as usize * CELL)
}

/// How much of the pixel at `x`, `y` the rounded tile covers.
fn covered(x: usize, y: usize) -> f32 {
    let outside = |at: usize| {
        let at = at as f32 + 0.5;
        (RADIUS - at).max(at - (SIDE as f32 - RADIUS)).max(0.0)
    };
    (RADIUS + 0.5 - outside(x).hypot(outside(y))).clamp(0.0, 1.0)
}

fn drawn(monogram: &str, ink: [u8; 3]) -> Option<Pixels> {
    let (coverage, width) = letters()?;
    let cells: Vec<usize> = monogram.chars().map(cell).collect::<Option<_>>()?;
    let left = SIDE.checked_sub(cells.len() * CELL)? / 2;
    let mut rgba = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let letter = x.checked_sub(left).and_then(|x| {
                let start = cells.get(x / CELL)?;
                coverage.get(y * width + start + x % CELL)
            });
            let letter = f32::from(letter.copied().unwrap_or(0)) / 255.0;
            let alpha = (letter + TILE * (1.0 - letter)) * covered(x, y);
            rgba.extend_from_slice(&ink);
            rgba.push((alpha * 255.0).round() as u8);
        }
    }
    Some(Pixels::from_rgba(SIDE as u32, SIDE as u32, rgba))
}

/// A part of a [`Color`], which is linear light, as a byte of sRGB.
fn byte(part: f32) -> u8 {
    let encoded = if part <= 0.003_130_8 {
        part * 12.92
    } else {
        1.055 * part.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// The side a drawing is made at: it is shown at under half of it, on screens of up to two.
const DRAWING: u32 = 56;

fn rasterized(icon: &Icon, [r, g, b]: [u8; 3]) -> Option<Pixels> {
    let side = icon.view;
    let file = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}" color="#{r:02x}{g:02x}{b:02x}">{}</svg>"##,
        icon.body
    );
    let options = SvgRasterOptions::new(DRAWING);
    let (width, height, rgba) = rune::svg_rgba_with_options(file.as_bytes(), &options).ok()?;
    Some(Pixels::from_rgba(width, height, rgba))
}

/// The drawing `icon` in `ink`. Each is made once, so that it keeps one identity.
pub fn drawing(icon: &'static Icon, ink: Color) -> Option<Pixels> {
    type Made = HashMap<(&'static str, [u8; 3]), Option<Pixels>>;
    static MADE: OnceLock<Mutex<Made>> = OnceLock::new();
    let ink = [ink.r, ink.g, ink.b].map(byte);
    let mut made = MADE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    made.entry((icon.name, ink))
        .or_insert_with(|| rasterized(icon, ink))
        .clone()
}

/// The tile of `monogram` in `ink`; `None` for letters that are not drawn. Each is made once, so
/// that it keeps one identity.
pub fn mark(monogram: &str, ink: Color) -> Option<Pixels> {
    type Made = HashMap<(String, [u8; 3]), Option<Pixels>>;
    static MADE: OnceLock<Mutex<Made>> = OnceLock::new();
    let [r, g, b] = [ink.r, ink.g, ink.b].map(byte);
    let mut made = MADE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    made.entry((monogram.to_owned(), [r, g, b]))
        .or_insert_with(|| drawn(monogram, [r, g, b]))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_letters_are_a_tile_that_is_made_once() {
        let ink = Color::WHITE;
        let tile = mark("LE", ink).unwrap();
        assert_eq!(tile.size(), (28, 28));
        let again = mark("LE", ink).unwrap();
        assert_eq!(again.signature(), tile.signature());
        assert!(mark("G2", ink).is_some());
        // Letters that are not drawn leave the chat's sign.
        assert!(mark("港", ink).is_none());
    }

    #[test]
    fn a_drawing_is_made_in_its_ink() {
        static BOX: Icon = Icon {
            name: "box",
            view: 24.0,
            body: r#"<g fill="none" stroke="currentColor" stroke-width="6"><path d="M0 0h24v24H0z"/></g>"#,
        };
        let red = Color::srgb(0xff_0000);
        let drawn = drawing(&BOX, red).unwrap();
        assert_eq!(drawn.size(), (56, 56));
        assert_eq!(drawing(&BOX, red).unwrap().signature(), drawn.signature());
        assert_ne!(
            drawing(&BOX, Color::WHITE).unwrap().signature(),
            drawn.signature()
        );
        assert_eq!(drawn.rgba()[..4], [0xff, 0, 0, 0xff]);
    }
}
