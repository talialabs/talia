//! A picture on the clipboard. Rune reads only text from it.

use talia_native_client::send::Picture;

/// The clipboard's picture as a PNG, if it holds one.
pub fn picture() -> Option<Picture> {
    let image = arboard::Clipboard::new().ok()?.get_image().ok()?;
    let (width, height) = (
        u32::try_from(image.width).ok()?,
        u32::try_from(image.height).ok()?,
    );
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&image.bytes).ok()?;
    writer.finish().ok()?;
    if bytes.len() <= talia_native_client::send::LARGEST_PICTURE {
        return Picture::new("pasted.png", bytes);
    }
    match crate::app::settings_chat::fit(&bytes, true)? {
        crate::app::settings_chat::Fit::Changed(bytes) => Picture::new("pasted.png", bytes),
        crate::app::settings_chat::Fit::Same => None,
    }
}
