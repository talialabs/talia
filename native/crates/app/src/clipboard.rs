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
    // One larger than the server takes is brought down where it is attached.
    Some(Picture {
        name: "pasted.png".to_owned(),
        mime: "image/png",
        bytes: bytes.into(),
        source: None,
    })
}
