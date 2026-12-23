//! What a picture is made of before it is attached (`resizeImageAttachments`).

use talia_native_client::send::{LARGEST_PICTURE, Picture};

use super::Main;
use crate::draw;

impl Main {
    /// The picture of a file that may be larger than the server takes.
    pub(crate) fn picture_of(&self, name: &str, bytes: Vec<u8>) -> Option<Picture> {
        if bytes.len() <= LARGEST_PICTURE {
            return Picture::new(name, bytes);
        }
        let resize = self.device().on("resizeImageAttachments");
        match fit(&bytes, resize)? {
            Fit::Changed(bytes) => Picture::new(name, bytes),
            Fit::Same => None,
        }
    }

    /// The picture to attach: scaled to what the setting allows.
    pub(crate) fn resized(&self, picture: Picture) -> Picture {
        if !self.device().on("resizeImageAttachments") {
            return picture;
        }
        match fit(&picture.bytes, true) {
            Some(Fit::Changed(bytes)) => Picture::new(&picture.name, bytes).unwrap_or(picture),
            _ => picture,
        }
    }
}

/// The longest edge of an attached picture that is resized (`IMAGE_ATTACHMENT_MAX_EDGE`).
const EDGE: u32 = 2000;
/// The largest picture that is read at all (`MAX_COMPRESSIBLE_SOURCE_BYTES`).
pub const LARGEST_SOURCE: u64 = 50 * 1024 * 1024;
const QUALITY: [u8; 4] = [92, 85, 78, 68];
const SCALES: [f64; 3] = [1.0, 0.75, 0.55];

pub enum Fit {
    /// It goes as it is.
    Same,
    Changed(Vec<u8>),
}

/// The picture as it can be attached (`compressImageToByteLimit`): with `resize`, a PNG or JPEG is
/// no larger than 2000px on a side; whatever is larger than the server takes is written again,
/// smaller. None when that cannot be done.
#[must_use]
pub fn fit(file: &[u8], resize: bool) -> Option<Fit> {
    let limits = rune::image::ImageLimits::default();
    let info = rune::image::probe_raster(file, limits).ok();
    let size = info.map(|info| info.upright_size.unwrap_or(info.encoded_size));
    let longest = size.map_or(0, |[width, height]| width.max(height));
    let scaled = resize
        && longest > EDGE
        && matches!(file, [0x89, b'P', b'N', b'G', ..] | [0xFF, 0xD8, 0xFF, ..]);
    let mut from = file.to_vec();
    let mut changed = false;
    if scaled && let Some(bytes) = written(file, EDGE, None) {
        from = bytes;
        changed = true;
    }
    if from.len() <= LARGEST_PICTURE {
        return Some(if changed {
            Fit::Changed(from)
        } else {
            Fit::Same
        });
    }
    let base = if resize { longest.min(EDGE) } else { longest };
    for scale in SCALES {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a side"
        )]
        let edge = (f64::from(base) * scale).round().max(1.0) as u32;
        for quality in QUALITY {
            let bytes = written(file, edge, Some(quality))?;
            if bytes.len() <= LARGEST_PICTURE {
                return Some(Fit::Changed(bytes));
            }
        }
    }
    None
}

/// The picture at no more than `edge` a side, in its own format, or as a JPEG of `quality` on
/// white.
fn written(file: &[u8], edge: u32, quality: Option<u8>) -> Option<Vec<u8>> {
    let limits = rune::image::ImageLimits::default();
    let (width, height, rgba) = rune::image::raster_rgba_contain(file, edge, edge, limits).ok()?;
    match quality {
        None => draw::encode(file, width, height, &rgba),
        Some(quality) => {
            let rgb: Vec<u8> = (rgba.as_chunks::<4>().0.iter())
                .flat_map(|&[r, g, b, a]| {
                    let white = |one: u8| {
                        let one = u32::from(one) * u32::from(a) + 255 * u32::from(255 - a);
                        u8::try_from(one / 255).unwrap_or(u8::MAX)
                    };
                    [white(r), white(g), white(b)]
                })
                .collect();
            rune::image::encode_jpeg_rgb8(width, height, &rgb, quality).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Vec<u8> {
        let rgba = vec![200; (width * height * 4) as usize];
        rune::image::encode_png_rgba8(width, height, &rgba).expect("a PNG")
    }

    #[test]
    fn a_wide_picture_is_brought_to_2000_and_a_small_one_is_left() {
        let Some(Fit::Changed(bytes)) = fit(&picture(3000, 1500), true) else {
            panic!("not resized");
        };
        let info = rune::image::probe_raster(&bytes, rune::image::ImageLimits::default());
        assert_eq!(info.expect("a PNG").encoded_size, [2000, 1000]);
        assert!(matches!(fit(&picture(3000, 1500), false), Some(Fit::Same)));
        assert!(matches!(fit(&picture(1200, 900), true), Some(Fit::Same)));
        assert!(Picture::new("a.png", bytes).is_some());
    }
}
