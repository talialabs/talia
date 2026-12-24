//! Pictures that move: GIF, and the WebP and PNG files that do. A still copy of a picture is what
//! is shown first; once the frames of one that moves are read they take its place.
//!
//! Rune plays what is on screen and nothing else: a frame is asked for when the one before it is
//! drawn. Of a long one it keeps the first frame, the file, and two more frames.

use std::sync::Arc;

use rune::image::ImageLimits;
use rune::{Image, Pixels, Tx};

use super::pages::Page;
use super::{App, Main};

/// Frames that take more than this together are read while they play, two at a time.
const TOGETHER: u64 = 4 * 1024 * 1024;

/// The dots of the largest picture that plays. Rune keeps what the open files are drawn on up to
/// 64 MiB, at eight bytes a dot, and where two together need more neither gets on: the tile over
/// the message field and the viewer it opens are two.
const LARGEST_MOVING: u64 = 4_000_000;

/// How a picture that may move is read: a very large one stands still.
pub(super) fn limits(file: &[u8]) -> ImageLimits {
    if stands_still(file) {
        return first_frame();
    }
    ImageLimits::new().with_stream_animations_over(TOGETHER)
}

/// Whether it could move but is too large to.
pub(super) fn stands_still(file: &[u8]) -> bool {
    may_move(file) && !moves_cheaply(file)
}

fn moves_cheaply(file: &[u8]) -> bool {
    let info = rune::image::probe_raster(file, ImageLimits::new());
    info.is_ok_and(|info| {
        let [width, height] = info.encoded_size.map(u64::from);
        width * height <= LARGEST_MOVING
    })
}

/// What the clipboard takes is one picture.
pub(super) fn first_frame() -> ImageLimits {
    ImageLimits::new().with_first_frame_only(true)
}

/// Whether the file may have several frames, by its beginning.
pub(super) fn may_move(file: &[u8]) -> bool {
    match file {
        [b'G', b'I', b'F', b'8', ..] => true,
        // The flag for frames of an extended file.
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            b'V',
            b'P',
            b'8',
            b'X',
            ..,
        ] => file.get(20).is_some_and(|flags| flags & 0b10 != 0),
        // Frames are announced before the first of them.
        [0x89, b'P', b'N', b'G', ..] => {
            let mut chunks = file.get(8..).unwrap_or_default();
            while let [a, b, c, d, kind @ ..] = chunks {
                match kind.get(..4) {
                    Some(b"acTL") => return true,
                    Some(b"IDAT") | None => return false,
                    Some(_) => {}
                }
                let length = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
                // The kind, what is in it and the sum over it.
                chunks = kind.get(length.saturating_add(8)..).unwrap_or_default();
            }
            false
        }
        _ => false,
    }
}

/// What is drawn of a picture: its frames once they are here, before that the still copy.
pub(super) fn shown<'a>(moving: Option<&'a Image>, still: &'a Pixels) -> &'a Pixels {
    match moving {
        Some(image) if image.is_animated() => image.pixels(),
        _ => still,
    }
}

impl Main {
    /// The frames of a picture that moves, no larger than `most` across and down.
    pub(super) fn frames_of(&mut self, file: &Arc<[u8]>, most: u32) -> Option<Image> {
        if !may_move(file) || !moves_cheaply(file) {
            return None;
        }
        #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
        let most = most as f32;
        let image =
            self.picture_cache()
                .load_scaled_with_limits(Arc::clone(file), most, 1.0, limits(file));
        self.await_frames(image.clone());
        Some(image)
    }
}

impl App {
    /// They stand still where the system asks for less motion, while the window is not seen, and
    /// under the settings and the usage page, which lie over everything.
    pub(crate) fn hold_pictures(&mut self, tx: &mut Tx) {
        let covered = self
            .main()
            .is_some_and(|main| main.settings_page().is_some() || main.page() == Some(Page::Usage));
        let held = self.still.get() || self.unseen || covered;
        if held != self.pictures_held {
            self.pictures_held = held;
            tx.set_animated_images_paused(held);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::conversation::decode;
    use super::*;

    fn chunk(kind: &[u8], length: u32) -> Vec<u8> {
        let mut chunk = length.to_be_bytes().to_vec();
        chunk.extend_from_slice(kind);
        chunk.resize(12 + length as usize, 0);
        chunk
    }

    fn png(chunks: &[(&[u8], u32)]) -> Vec<u8> {
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, length) in chunks {
            file.extend(chunk(kind, *length));
        }
        file
    }

    #[test]
    fn a_very_large_one_stands_still() {
        let gif = |side: u16| {
            let side = side.to_le_bytes();
            [&b"GIF89a"[..], &side, &side, &[0, 0, 0, 0x3b]].concat()
        };
        assert!(moves_cheaply(&gif(2000)));
        assert!(!moves_cheaply(&gif(2001)));
    }

    #[test]
    fn a_files_beginning_says_whether_it_may_move() {
        assert!(may_move(b"GIF89a"));
        assert!(!may_move(&[0xff, 0xd8, 0xff]));
        assert!(!may_move(b""));
        let webp = |flags: u8| [&b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0"[..], &[flags]].concat();
        assert!(may_move(&webp(0b0001_0010)));
        assert!(!may_move(&webp(0b0001_0000)));
        assert!(may_move(&png(&[(b"IHDR", 13), (b"acTL", 8), (b"IDAT", 4)])));
        assert!(!may_move(&png(&[
            (b"IHDR", 13),
            (b"IDAT", 4),
            (b"acTL", 8)
        ])));
        assert!(!may_move(&png(&[(b"IHDR", 13)])));
        assert!(!may_move(&png(&[(b"IHDR", u32::MAX)])[..30]));
    }

    /// Two dots across and one down: blue, red.
    fn bmp() -> Vec<u8> {
        let mut file = b"BM".to_vec();
        for number in [62_u32, 0, 54, 40, 2, 1] {
            file.extend(number.to_le_bytes());
        }
        file.extend([1, 0, 24, 0]);
        for number in [0_u32, 8, 0, 0, 0, 0] {
            file.extend(number.to_le_bytes());
        }
        file.extend([255, 0, 0, 0, 0, 255, 0, 0]);
        file
    }

    #[test]
    fn a_bitmap_is_a_picture() {
        let read = decode(&bmp(), 64, 64).expect("a picture");
        assert_eq!(read.natural, (2, 1));
        assert_eq!(read.rgba, [0, 0, 255, 255, 255, 0, 0, 255]);
    }

    /// A Mac reads it by itself. A Linux needs a library for it that not every one has.
    #[test]
    fn an_avif_is_a_picture_where_the_system_reads_it() {
        let read = decode(include_bytes!("../../tests/data/red.avif"), 64, 64);
        let Some(read) = read else {
            assert_eq!(std::env::consts::OS, "linux", "a Mac reads it");
            return;
        };
        assert_eq!(read.natural, (16, 16));
        let [red, green, blue, seen, ..] = read.rgba[..] else {
            panic!("no dots");
        };
        assert!(red > 230 && green < 25 && blue < 25 && seen == 255);
    }
}
