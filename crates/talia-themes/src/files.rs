//! The theme files of the themes folder (`environmentTheme.ts`): read without
//! following links, written whole.

use std::fs;
use std::io::{ErrorKind, Read, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::rules;

const MAX_FILES: usize = 32;
/// The longest CSS in any JSON encoding, and the colors.
pub const MAX_FILE_BYTES: u64 = 6 * 100_000 + 16 * 1024;
/// Clients keep every published theme, and have about 5 MB to do it in.
const MAX_TOTAL_BYTES: usize = 2 * 1024 * 1024;
const BACKGROUNDS: [&str; 4] = ["webp", "png", "jpg", "jpeg"];
const MAX_BACKGROUND_BYTES: u64 = 16 * 1024 * 1024;

/// The text of a regular file of at most `max` bytes; `None` for a link, a
/// pipe or anything else.
#[must_use]
pub fn read_guarded(path: &Path, max: u64) -> Option<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() || info.len() > max {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// The revision of the image published beside a theme.
fn background(folder: &Path, id: &str) -> Option<String> {
    BACKGROUNDS.iter().find_map(|extension| {
        let info = fs::symlink_metadata(folder.join(format!("{id}.{extension}"))).ok()?;
        if !info.is_file() || info.len() > MAX_BACKGROUND_BYTES {
            return None;
        }
        let nanos = i128::from(info.mtime()) * 1_000_000_000 + i128::from(info.mtime_nsec());
        let parts = [
            u128::from(info.ino()),
            u128::from(info.len()),
            nanos.unsigned_abs(),
        ];
        Some(parts.map(base36).join("-"))
    })
}

/// The image published beside theme `id`, opened so that what is read is what
/// was looked at (`findThemeBackground`, then `openMediaFile`): a regular file
/// in the themes folder, not a link, and not one over the limit.
#[must_use]
pub fn background_image(folder: &Path, id: &str) -> Option<(PathBuf, fs::File)> {
    if !rules::is_id(id) {
        return None;
    }
    // The themes folder may be a link; the file in it may not.
    let folder = fs::canonicalize(folder).ok()?;
    BACKGROUNDS.iter().find_map(|extension| {
        let path = folder.join(format!("{id}.{extension}"));
        let before = fs::symlink_metadata(&path).ok()?;
        if !before.is_file() || before.len() > MAX_BACKGROUND_BYTES {
            return None;
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .ok()?;
        let info = file.metadata().ok()?;
        let same = info.dev() == before.dev() && info.ino() == before.ino();
        (info.is_file() && same).then_some((path, file))
    })
}

fn base36(mut number: u128) -> String {
    let mut digits = Vec::new();
    loop {
        let digit = u32::try_from(number % 36).unwrap_or_default();
        digits.extend(char::from_digit(digit, 36));
        number /= 36;
        if number == 0 {
            return digits.iter().rev().collect();
        }
    }
}

/// `readPublishedThemes`: `{id, ...file, background?}` for each file that fits,
/// by name, as many as the limits allow.
#[must_use]
pub fn published(folder: &Path) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    names.sort_unstable();
    let mut themes = Vec::new();
    let (mut examined, mut total) = (0, 0);
    for name in names {
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if !rules::is_id(id) || !rules::is_publishable(id) {
            continue;
        }
        examined += 1;
        if examined > MAX_FILES {
            tracing::warn!("ignoring environment theme files past the limit");
            break;
        }
        let Some(text) = read_guarded(&folder.join(&name), MAX_FILE_BYTES) else {
            tracing::warn!(file = %name, "ignoring unusable environment theme file");
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        let file = serde_json::from_str::<Value>(&text).ok();
        let Some(file) = file.as_ref().and_then(rules::theme_file) else {
            tracing::warn!(file = %name, "ignoring invalid environment theme");
            continue;
        };
        if !rules::has_colors(&file) {
            tracing::warn!(file = %name, "ignoring environment theme without colors");
            continue;
        }
        total += text.len();
        if total > MAX_TOTAL_BYTES {
            tracing::warn!("ignoring environment themes past the total size limit");
            break;
        }
        let mut theme = Map::new();
        theme.insert("id".to_owned(), id.into());
        theme.extend(file);
        if let Some(revision) = background(folder, id) {
            theme.insert("background".to_owned(), revision.into());
        }
        themes.push(theme.into());
    }
    themes
}

/// Puts `text` where `destination` is, whole or not at all.
pub(crate) fn replace(destination: &Path, text: &str) -> std::io::Result<()> {
    let mut staging = destination.as_os_str().to_owned();
    staging.push(format!(".staging-{}", std::process::id()));
    let staging = std::path::PathBuf::from(staging);
    // A link left there is removed, never written through.
    remove(&staging)?;
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&staging, destination));
    if written.is_err() {
        let _ = remove(&staging);
    }
    written
}

/// Removes the file or link at `path`, if there is one.
pub(crate) fn remove(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
