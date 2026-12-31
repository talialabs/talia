//! A PNG with fewer pixels, for an app that draws it small.
//!
//! The file may come from an agent, so nothing of it is trusted: its header says how large it is
//! before anything is read, and its rows go through one at a time. What is held is one row of it, one
//! of the copy, and the copy.

use std::io::{BufRead, Seek};
use std::sync::LazyLock;

use png::{BitDepth, ColorType, Decoder, DeflateCompression, Encoder, Filter, Info, Limits};
use png::{Reader, Transformations};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most pixels a picture may have, 40 million: a screen of 6,016 by 3,384 has 20.
const MOST_PIXELS: u64 = 40_000_000;
/// And the longest side.
const LONGEST: u32 = 32_768;
/// The most a side may be asked for with. The copy and its file are held whole, 50 MB at most.
const LARGEST_FIT: u32 = 2048;
/// What the decoder may take: a row is at most a quarter of a megabyte, a colour profile a few.
const MOST_MEMORY: usize = 16 * 1024 * 1024;

/// The room a client has for a picture, in pixels of its screen. It is asked for beside the
/// resource of `assets.createUrl` (talia's own) and stands in the signed claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Fit {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Fit {
    /// `None` for what is no such room: then the picture is sent as it is.
    pub(crate) fn of(value: &Value) -> Option<Self> {
        let fit = Self::deserialize(value).ok()?;
        let side = 16..=LARGEST_FIT;
        (side.contains(&fit.width) && side.contains(&fit.height)).then_some(fit)
    }

    /// The size of a picture in here, its shape kept. `None` when it has no more pixels than that.
    fn size_of(self, width: u32, height: u32) -> Option<(u32, u32)> {
        let by = f64::min(
            f64::from(self.width) / f64::from(width),
            f64::from(self.height) / f64::from(height),
        );
        let side = |of: u32| (f64::from(of) * by).round().max(1.0) as u32;
        (by < 1.0).then(|| (side(width), side(height)))
    }
}

/// How bright each of the 256 values is. Light is what is averaged, as the app does it.
static LIGHT: LazyLock<[f32; 256]> = LazyLock::new(|| {
    let mut light = [0.0; 256];
    for (value, light) in (0_u8..=255).zip(&mut light) {
        let value = f32::from(value) / 255.0;
        *light = if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        };
    }
    light
});

/// The way back, for as many steps of light as the darkest values need.
static VALUES: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (0..=u16::MAX)
        .map(|step| {
            let light = f32::from(step) / STEPS;
            byte(if light <= 0.003_130_8 {
                light * 12.92
            } else {
                1.055 * light.powf(1.0 / 2.4) - 0.055
            })
        })
        .collect()
});
const STEPS: f32 = 65_535.0;

fn byte(part: f32) -> u8 {
    (part * 255.0 + 0.5) as u8
}

fn value(light: f32) -> u8 {
    VALUES[usize::from((light * STEPS + 0.5) as u16)]
}

/// Which pixels one of the copy is made of: the first, and how much each counts.
struct Part {
    first: usize,
    counts: Vec<f32>,
}

/// `from` pixels as `to`, each the average of what it covers.
fn parts(from: u32, to: u32) -> Vec<Part> {
    let (long, short) = (u64::from(from), u64::from(to));
    // In parts of a pixel of which each of the copy has `long` and each of the picture `short`.
    (0..short)
        .map(|at| {
            let (start, end) = (at * long, (at + 1) * long);
            let first = start / short;
            let counts = (first..end.div_ceil(short))
                .map(|pixel| {
                    let covered = end.min((pixel + 1) * short) - start.max(pixel * short);
                    share(covered, long)
                })
                .collect();
            Part {
                first: usize::try_from(first).unwrap_or(usize::MAX),
                counts,
            }
        })
        .collect()
}

fn share(part: u64, whole: u64) -> f32 {
    part as f32 / whole as f32
}

/// Makes the copy of the picture in `file` that `fit` has room for, as a PNG. `None` for whatever is
/// to be sent as it is: what has no more pixels than that, what moves, what is no PNG or a broken or
/// too large one, and what the copy could not say.
pub(crate) fn shrink(file: impl BufRead + Seek, fit: Fit) -> Option<Vec<u8>> {
    let limits = Limits { bytes: MOST_MEMORY };
    let mut decoder = Decoder::new_with_limits(file, limits);
    decoder.set_transformations(Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    let (width, height) = decoder.read_header_info().ok()?.size();
    let pixels = u64::from(width) * u64::from(height);
    if width.max(height) > LONGEST || pixels > MOST_PIXELS {
        return None;
    }
    let size = fit.size_of(width, height)?;
    let reader = decoder.read_info().ok()?;
    let info = reader.info();
    // Rows that come in several passes would have to be held all at once.
    let plain = !info.interlaced
        && info.animation_control.is_none()
        && info.coding_independent_code_points.is_none();
    if !plain {
        return None;
    }
    match reader.output_color_type() {
        (ColorType::Grayscale, BitDepth::Eight) => copy::<1>(reader, size),
        (ColorType::GrayscaleAlpha, BitDepth::Eight) => copy::<2>(reader, size),
        (ColorType::Rgb, BitDepth::Eight) => copy::<3>(reader, size),
        (ColorType::Rgba, BitDepth::Eight) => copy::<4>(reader, size),
        _ => None,
    }
}

/// `N` values to a pixel; with 2 and 4 the last says how much is seen of it.
fn copy<const N: usize>(
    mut reader: Reader<impl BufRead + Seek>,
    (width, height): (u32, u32),
) -> Option<Vec<u8>> {
    let info = reader.info();
    let (across, down) = (parts(info.width, width), parts(info.height, height));
    let mut row = vec![[0.0_f32; N]; usize::try_from(info.width).ok()?];
    let mut narrow = vec![[0.0_f32; N]; across.len()];
    let mut made: Vec<[u8; N]> = Vec::with_capacity(across.len() * down.len());
    // The row of the copy that is being made, and the next, which begins in the same row.
    let mut sums = vec![[0.0_f32; N]; across.len()];
    let mut at = 0;
    for part in &down {
        sums.fill([0.0; N]);
        for (index, count) in part.counts.iter().enumerate() {
            // The last row of the one before can be the first of this one: it is still here.
            while at <= part.first + index {
                let line = reader.next_row().ok()??;
                read(line.data(), &mut row)?;
                squeeze(&row, &across, &mut narrow);
                at += 1;
            }
            for (sum, pixel) in sums.iter_mut().zip(&narrow) {
                for (sum, value) in sum.iter_mut().zip(pixel) {
                    *sum += value * count;
                }
            }
        }
        made.extend(sums.iter().map(written));
    }
    // What stands behind the picture is part of the file: a broken end is a broken file.
    reader.finish().ok()?;
    let seen_through = N.is_multiple_of(2) && made.iter().any(|pixel| pixel[N - 1] < 255);
    encode(reader.info(), &made, (width, height), seen_through)
}

/// The light of a row of the picture, each pixel as much as is seen of it.
fn read<const N: usize>(line: &[u8], row: &mut [[f32; N]]) -> Option<()> {
    let light = &*LIGHT;
    let (pixels, rest) = line.as_chunks::<N>();
    if !rest.is_empty() || pixels.len() != row.len() {
        return None;
    }
    for (pixel, values) in row.iter_mut().zip(pixels) {
        let seen = if N.is_multiple_of(2) {
            f32::from(values[N - 1]) / 255.0
        } else {
            1.0
        };
        for (to, value) in pixel.iter_mut().zip(values) {
            *to = light[usize::from(*value)] * seen;
        }
        if N.is_multiple_of(2) {
            pixel[N - 1] = seen;
        }
    }
    Some(())
}

fn squeeze<const N: usize>(row: &[[f32; N]], across: &[Part], narrow: &mut [[f32; N]]) {
    for (to, part) in narrow.iter_mut().zip(across) {
        let mut sum = [0.0; N];
        for (pixel, count) in row[part.first..].iter().zip(&part.counts) {
            for (sum, value) in sum.iter_mut().zip(pixel) {
                *sum += value * count;
            }
        }
        *to = sum;
    }
}

fn written<const N: usize>(pixel: &[f32; N]) -> [u8; N] {
    if N % 2 == 1 {
        return pixel.map(value);
    }
    let seen = pixel[N - 1];
    let shown = byte(seen);
    if shown == 0 {
        return [0; N];
    }
    let mut out = pixel.map(|light| value(light / seen));
    out[N - 1] = shown;
    out
}

/// The copy as a file, with what the picture says about its colours and which way is up.
fn encode<const N: usize>(
    of: &Info<'_>,
    pixels: &[[u8; N]],
    (width, height): (u32, u32),
    seen_through: bool,
) -> Option<Vec<u8>> {
    let mut info = Info::with_size(width, height);
    info.bit_depth = BitDepth::Eight;
    info.color_type = match (N > 2, seen_through) {
        (false, false) => ColorType::Grayscale,
        (false, true) => ColorType::GrayscaleAlpha,
        (true, false) => ColorType::Rgb,
        (true, true) => ColorType::Rgba,
    };
    // The reader puts them elsewhere than where the encoder looks.
    info.source_gamma = of.gama_chunk;
    info.source_chromaticities = of.chrm_chunk;
    info.icc_profile.clone_from(&of.icc_profile);
    // The encoder writes one of the two, and the profile says more.
    info.srgb = of.srgb.filter(|_| of.icc_profile.is_none());
    info.exif_metadata.clone_from(&of.exif_metadata);
    let kept = info.color_type.samples();
    let data: Vec<u8> = pixels
        .iter()
        .flat_map(|one| &one[..kept])
        .copied()
        .collect();
    let mut file = Vec::new();
    let mut encoder = Encoder::with_info(&mut file, info).ok()?;
    encoder.set_deflate_compression(DeflateCompression::Level(6));
    encoder.set_filter(Filter::Adaptive);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&data).ok()?;
    writer.finish().ok()?;
    Some(file)
}

#[cfg(test)]
#[path = "shrink_tests.rs"]
mod tests;
