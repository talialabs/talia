//! The media types upstream gives a file name. `mime.json` is written from
//! upstream's own tables by `tests/upstream/functions.mjs`.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

#[derive(Deserialize)]
struct Tables {
    /// `Mime.getType` of the `mime` package.
    standard: HashMap<String, String>,
    /// `mediaMimeTypeFromExtension`, for static files the package does not know.
    media: HashMap<String, String>,
    /// `hostPreviewMimeTypeFromExtension`, for assets shown inline.
    preview: HashMap<String, String>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    serde_json::from_str(include_str!("mime.json")).expect("mime.json is generated and valid")
});

/// The extension of a path's last segment, lower case, without the dot.
fn extension(path: &str) -> Option<String> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let (_, extension) = name.rsplit_once('.')?;
    Some(extension.to_ascii_lowercase())
}

pub(crate) fn standard(path: &str) -> Option<&'static str> {
    TABLES.standard.get(&extension(path)?).map(String::as_str)
}

pub(crate) fn media(path: &str) -> Option<&'static str> {
    TABLES.media.get(&extension(path)?).map(String::as_str)
}

pub(crate) fn preview(path: &str) -> Option<&'static str> {
    TABLES.preview.get(&extension(path)?).map(String::as_str)
}

/// The type of a static file (`http.ts:1219-1240`): the header upstream sends,
/// with the character set its HTML carries.
pub(crate) fn static_file(path: &str) -> &'static str {
    match standard(path).or_else(|| media(path)) {
        Some("text/html") => "text/html; charset=utf-8",
        Some(other) => other,
        None => "application/octet-stream",
    }
}

/// Whether the standard table gives `extension` (with its dot) the type `mime`.
pub(crate) fn standard_names(extension: &str, mime: &str) -> bool {
    TABLES
        .standard
        .get(extension.trim_start_matches('.'))
        .is_some_and(|found| found.eq_ignore_ascii_case(mime))
}
