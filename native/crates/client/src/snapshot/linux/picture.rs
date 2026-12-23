//! The bounds of a picture taken on Linux (`resizeLinuxCapture`, `readPortalPng`).

use crate::snapshot::{Failure, png_size};

/// A larger file is not read.
pub const MAX_PNG_BYTES: u64 = 32 * 1024 * 1024;
/// The largest a picture is kept (`resizeLinuxCapture`).
const MOST: (u32, u32) = (2_560, 1_600);
/// No screen is this large; a header that says more is not decoded.
const MOST_PIXELS: u64 = 64 * 1024 * 1024;

fn bad(why: impl ToString) -> Failure {
    Failure::Failed(why.to_string())
}

/// The size `(width, height)` is brought to, if it is larger than a picture is kept.
fn smaller((width, height): (u32, u32)) -> Option<(u32, u32)> {
    let (width, height) = (u64::from(width.max(1)), u64::from(height.max(1)));
    let (most_width, most_height) = (u64::from(MOST.0), u64::from(MOST.1));
    if width <= most_width && height <= most_height {
        return None;
    }
    // The side that is further over sets the scale; the other is rounded to the nearest.
    let (top, bottom) = if most_width * height <= most_height * width {
        (most_width, width)
    } else {
        (most_height, height)
    };
    let to = |side: u64| u32::try_from((side * top * 2 + bottom) / (bottom * 2)).unwrap_or(1);
    Some((to(width).max(1), to(height).max(1)))
}

/// Each pixel of the result is the mean of the pixels it covers.
fn shrink(pixels: &[u8], from: (u32, u32), to: (u32, u32), channels: usize) -> Vec<u8> {
    let (from_width, from_height) = (from.0 as usize, from.1 as usize);
    let (width, height) = (to.0 as usize, to.1 as usize);
    let mut out = Vec::with_capacity(width * height * channels);
    let span = |at: usize, of: usize, within: usize| {
        let start = at * within / of;
        start..((at + 1) * within / of).max(start + 1).min(within)
    };
    for y in 0..height {
        let rows = span(y, height, from_height);
        for x in 0..width {
            let columns = span(x, width, from_width);
            let mut sum = [0_u64; 4];
            for row in rows.clone() {
                for column in columns.clone() {
                    let at = (row * from_width + column) * channels;
                    for (sum, &value) in sum.iter_mut().zip(&pixels[at..at + channels]) {
                        *sum += u64::from(value);
                    }
                }
            }
            let count = (rows.len() * columns.len()) as u64;
            out.extend(
                sum.iter()
                    .take(channels)
                    .map(|sum| u8::try_from((sum + count / 2) / count).unwrap_or(u8::MAX)),
            );
        }
    }
    out
}

fn resize(png: &[u8], to: (u32, u32)) -> Result<Vec<u8>, Failure> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(bad)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| bad("too large"))?;
    let mut pixels = vec![0; size];
    let info = reader.next_frame(&mut pixels).map_err(bad)?;
    let shrunk = shrink(
        &pixels[..info.buffer_size()],
        (info.width, info.height),
        to,
        info.color_type.samples(),
    );
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, to.0, to.1);
    encoder.set_color(info.color_type);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(bad)?;
    writer.write_image_data(&shrunk).map_err(bad)?;
    writer.finish().map_err(bad)?;
    Ok(out)
}

/// The picture, no larger than the web app keeps one.
///
/// # Errors
/// What is not a PNG, or is too large a file.
pub fn fit(png: Vec<u8>) -> Result<Vec<u8>, Failure> {
    let size = png_size(&png)
        .filter(|_| png.len() as u64 <= MAX_PNG_BYTES)
        .filter(|&(w, h)| w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MOST_PIXELS)
        .ok_or_else(|| bad("not a picture that can be kept"))?;
    match smaller(size) {
        Some(to) => resize(&png, to),
        None => Ok(png),
    }
}

/// The picture in a file, brought to size. The file stays: whoever made it removes it.
///
/// # Errors
/// A file that is not a picture that can be kept.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn read(path: &std::path::Path) -> Result<Vec<u8>, Failure> {
    use std::io::Read as _;

    let file = std::fs::File::open(path).map_err(bad)?;
    let data = file.metadata().map_err(bad)?;
    if !data.is_file() || data.len() > MAX_PNG_BYTES {
        return Err(bad("not a picture that can be kept"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_PNG_BYTES)
        .read_to_end(&mut bytes)
        .map_err(bad)?;
    fit(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("a header");
        writer
            .write_image_data(&vec![200; (width * height * 3) as usize])
            .expect("the pixels");
        writer.finish().expect("an end");
        out
    }

    #[test]
    fn a_picture_is_kept_as_large_as_the_web_app_keeps_it() {
        assert_eq!(smaller((2_560, 1_600)), None);
        assert_eq!(smaller((5_120, 2_880)), Some((2_560, 1_440)));
        assert_eq!(smaller((3_000, 3_000)), Some((1_600, 1_600)));
        assert_eq!(smaller((1_000, 4_800)), Some((333, 1_600)));
        let small = picture(40, 20);
        assert_eq!(fit(small.clone()).expect("kept"), small);
        let large = fit(picture(5_120, 100)).expect("brought to size");
        assert_eq!(png_size(&large), Some((2_560, 50)));
        assert!(fit(b"not a picture".to_vec()).is_err());
    }
}
