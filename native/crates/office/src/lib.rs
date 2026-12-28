//! Office files for the File tab: the sheets of an Excel workbook, the slides of a PowerPoint
//! presentation and the pages of a Word document, as pictures. The engine is the web app's own (betteroffice), here as Rust. Such a
//! file may come from anyone: the app has it read in a process of its own.

mod check;
pub mod document;
mod fonts;
pub mod sheets;
pub mod slides;

use std::collections::HashSet;
use std::io::Cursor;

pub use check::Refused;

/// Pixels, four bytes each.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The pixels of a PNG file, how many bytes a line has, and how wide and high it is.
fn decoded(file: &[u8]) -> Option<(Vec<u8>, usize, [usize; 2])> {
    let mut reader = png::Decoder::new(Cursor::new(file)).read_info().ok()?;
    let mut all = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut all).ok()?;
    if (info.color_type, info.bit_depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return None;
    }
    let size = [info.width as usize, info.height as usize];
    Some((all, info.line_size, size))
}

/// The part of a PNG picture that begins at `from` and is `size` large.
fn cut(file: &[u8], from: [usize; 2], size: [usize; 2]) -> Option<Picture> {
    let (all, line, _) = decoded(file)?;
    let mut rgba = Vec::with_capacity(size[0] * size[1] * 4);
    for row in all.chunks(line).skip(from[1]).take(size[1]) {
        rgba.extend_from_slice(row.get(from[0] * 4..(from[0] + size[0]) * 4)?);
    }
    (!rgba.is_empty() && rgba.len() == size[0] * size[1] * 4).then_some(Picture {
        width: u32::try_from(size[0]).ok()?,
        height: u32::try_from(size[1]).ok()?,
        rgba,
    })
}

/// A file of these parts, by their paths: for tests and pictures of the app, so that no document of
/// anyone has to be kept.
#[must_use]
pub fn made(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut seen = HashSet::new();
    let parts: Vec<(String, Vec<u8>)> = { parts.iter() }
        .filter(|(path, _)| seen.insert(*path))
        .map(|(path, words)| ((*path).to_owned(), words.as_bytes().to_vec()))
        .collect();
    ooxml_opc::rezip_parts(&parts).unwrap_or_default()
}
