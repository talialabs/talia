//! A picture on the clipboard, for the key that pastes it. What the field pastes, Rune reads.

use talia_native_client::pasted_links::{PictureRole, picture_role};
use talia_native_client::send::Picture;

/// The clipboard's picture as a PNG, if it holds one that is pasted instead of its text. One that
/// goes with the text, or is a picture of it, is the field's paste to deal with.
pub fn picture() -> Option<Picture> {
    let mut board = arboard::Clipboard::new().ok()?;
    // Copied files go before a picture of them: a file manager adds its own. The field's paste
    // attaches them.
    if board.get().file_list().is_ok_and(|files| !files.is_empty()) {
        return None;
    }
    if let Ok(text) = board.get_text()
        && picture_role(&text, board.get().html().ok().as_deref()) != PictureRole::Instead
    {
        return None;
    }
    let image = board.get_image().ok()?;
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
        id: String::new(),
        name: "pasted.png".to_owned(),
        mime: "image/png",
        bytes: bytes.into(),
        source: None,
    })
}
