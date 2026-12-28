//! Office files as this crate reads and draws them. They are made here: no document of anyone is
//! kept.

mod document;
mod sheets;
mod slides;

use talia_native_office::Picture;

/// How many pixels are dark.
fn ink(picture: &Picture) -> usize {
    let pixels = picture.rgba.as_chunks::<4>().0.iter();
    pixels.filter(|pixel| pixel[0] < 100).count()
}
