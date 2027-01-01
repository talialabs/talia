//! The icon of a file, as the web app's `PierreEntryIcon` draws it. Which one is
//! `talia_native_client::file_icons`'; the drawings are in `drawings.rs` (see `NOTICE.md`).

mod drawings;

use rune::{Color, El, Icon, icon};
use talia_native_client::file_icons::{self, FileIcon};

fn drawn(found: FileIcon, dark: bool) -> Option<El> {
    let (sign, light, night) = drawings::drawing(found.name)?;
    let color = Color::srgb(if dark { night } else { light });
    Some(icon(sign, 14.0).color(color))
}

/// The drawing of the file at this path, for a chip, which colours it as its words.
pub fn sign_of(path: &str) -> Option<&'static Icon> {
    drawings::drawing(file_icons::of_path(path).name).map(|(sign, _, _)| sign)
}

/// The icon of the file at this path.
pub fn of_path(path: &str, dark: bool) -> Option<El> {
    drawn(file_icons::of_path(path), dark)
}

/// The icon of a language, if the language has one of its own.
pub fn of_language(language: &str, dark: bool) -> Option<El> {
    let found = file_icons::of_path(&file_icons::file_of(language));
    found.specific().then(|| drawn(found, dark)).flatten()
}

/// The drawing for the language of a code block and its colour (`LanguageIcon`). One without a drawing
/// of its own has that of a text.
pub fn of_code(language: &str, dark: bool) -> Option<(&'static Icon, Color)> {
    let language = if language.is_empty() { "txt" } else { language };
    let found = file_icons::of_path(&file_icons::file_of(language));
    let (sign, light, night) = drawings::drawing(found.name)?;
    Some((sign, Color::srgb(if dark { night } else { light })))
}
