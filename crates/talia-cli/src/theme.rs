//! `talia theme set|clear|show` (`cli/theme.ts`): the theme every client of this
//! environment is given, and the theme files published to it. It works on the
//! files of the data folder, with or without a server: a server picks a saved
//! file up by itself.

use std::fs;
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use talia_prims::{DateTimeUtc, js};
use talia_themes::rules;

use crate::failure::Failure;
use crate::spec::Line;
use crate::{Around, paths, server};

/// The server writes this file too, and only takes turns with itself.
const CONCURRENT_WRITE_ATTEMPTS: u32 = 5;
const INVALID_ID: &str =
    "is not a valid theme id (lowercase letters, digits, and hyphens; not an appearance keyword)";

pub(crate) struct Folders {
    pub settings: PathBuf,
    pub themes: PathBuf,
}

pub(crate) fn folders(around: &Around, line: &Line) -> Result<Folders, Failure> {
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let state_dir = server::options(around, &base_dir).state_dir;
    Ok(Folders {
        settings: state_dir.join("settings.json"),
        themes: state_dir.join("themes"),
    })
}

/// The settings file: its text, and the object in it. A file that cannot be read
/// is not taken for an empty one, which would be written over it.
pub(crate) fn read_settings(path: &Path) -> Result<(String, Map<String, Value>), Failure> {
    let raw = match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(_) => {
            return Err(Failure::new(format!(
                "Could not read {}. Fix its permissions, then run this again.",
                path.display()
            )));
        }
    };
    if js::trim(&raw).is_empty() {
        return Ok((raw, Map::new()));
    }
    match talia_json::parse_lenient(&raw) {
        Ok(Value::Object(settings)) => Ok((raw, settings)),
        _ => Err(Failure::new(format!(
            "{} is not a JSON object. Fix or remove it, then run this again.",
            path.display()
        ))),
    }
}

/// Rewrites the settings file with what `change` does to it.
pub(crate) fn update_settings(
    path: &Path,
    change: impl Fn(&mut Map<String, Value>),
) -> Result<(), Failure> {
    let mut attempt = 1;
    loop {
        let (raw, mut settings) = read_settings(path)?;
        change(&mut settings);
        let contents = format!("{}\n", talia_json::stringify_pretty(&settings.into()));
        let current = fs::read(path).unwrap_or_default();
        if String::from_utf8_lossy(&current) != raw {
            if attempt >= CONCURRENT_WRITE_ATTEMPTS {
                return Err(Failure::new(format!(
                    "{} kept changing while writing (gave up after {CONCURRENT_WRITE_ATTEMPTS} attempts). Try again.",
                    path.display()
                )));
            }
            attempt += 1;
            continue;
        }
        return talia_settings::write_atomically(path, contents.as_bytes())
            .map_err(|_| Failure::new(format!("Could not write {}.", path.display())));
    }
}

/// Sets the default theme, or removes it for an empty id.
fn write_default_theme(around: &Around, path: &Path, id: &str) -> Result<(), Failure> {
    let set_at = DateTimeUtc::now(around.env.clock.as_ref()).format_iso();
    update_settings(path, |settings| {
        if id.is_empty() {
            settings.shift_remove("defaultTheme");
            settings.shift_remove("defaultThemeSetAt");
        } else {
            // The time lets clients apply the same theme again.
            settings.insert("defaultTheme".to_owned(), id.into());
            settings.insert("defaultThemeSetAt".to_owned(), set_at.clone().into());
        }
    })
}

fn published_ids(themes: &Path) -> Vec<String> {
    let published = talia_themes::published(themes);
    let ids = published.iter().filter_map(|theme| theme["id"].as_str());
    ids.map(str::to_owned).collect()
}

fn refused(id: &str, problem: &str) -> Failure {
    Failure::new(format!("Theme \"{id}\" {problem}"))
}

/// A theme file that was just put in the themes folder, until the choice of it
/// is saved.
struct Publication {
    id: String,
    destination: PathBuf,
    /// The inode of what was put there: another publisher's file is left alone.
    written: u64,
    /// What stood there before.
    backup: Option<PathBuf>,
}

impl Publication {
    fn revert(&self) {
        let there = fs::symlink_metadata(&self.destination).map(|info| info.ino());
        let ours = there.as_ref().is_ok_and(|&inode| inode == self.written);
        let undone = match &self.backup {
            Some(backup) if ours || there.is_err() => fs::rename(backup, &self.destination),
            Some(backup) => fs::remove_file(backup),
            None if ours => fs::remove_file(&self.destination),
            None => Ok(()),
        };
        if let Err(error) = undone {
            crate::complain(&format!("The theme could not be taken back: {error}"));
        }
    }

    fn keep(&self) {
        if let Some(backup) = &self.backup {
            let _ = fs::remove_file(backup);
        }
    }
}

/// The theme of a file, checked as the server's reader will check it.
fn read_theme(
    source: &Path,
    shown: &str,
    named: Option<&str>,
) -> Result<(String, String), Failure> {
    let unreadable = || Failure::new(format!("Could not read {shown}."));
    let info = fs::metadata(source).map_err(|_| unreadable())?;
    if !info.is_file() {
        return Err(unreadable());
    }
    let limit = talia_themes::MAX_FILE_BYTES;
    if info.len() > limit {
        return Err(Failure::new(format!(
            "{shown} is larger than {limit} bytes, which is more than a theme can publish."
        )));
    }
    let resolved = fs::canonicalize(source).map_err(|_| unreadable())?;
    let text = talia_themes::read_guarded(&resolved, limit).ok_or_else(unreadable)?;
    let file = talia_json::parse(&text).ok();
    let file = file.as_ref().and_then(rules::theme_file).ok_or_else(|| {
        Failure::new(format!(
            "{shown} is not a valid theme file. Use a theme exported from talia, or a seeded file with name, appearance, canvas, and accent."
        ))
    })?;
    if !talia_themes::has_colors(&file) {
        return Err(Failure::new(format!("{shown} has no colors to publish.")));
    }
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    let cut = name.len().saturating_sub(".json".len());
    let stem = match name.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case(".json") => &name[..cut],
        _ => &name,
    };
    let id = named.unwrap_or(stem);
    if !talia_themes::is_id(id) || !talia_themes::is_publishable(id) {
        return Err(Failure::new(format!(
            "\"{id}\" {INVALID_ID}. Pass one with --id."
        )));
    }
    let css = file.get("css").and_then(Value::as_str);
    if css.is_some_and(rules::loads_remote_files) {
        return Err(refused(
            id,
            "has CSS that loads files. Remove @import, image-set(), and url() that is not data: or #id.",
        ));
    }
    Ok((id.to_owned(), text))
}

/// Puts the theme file `source` into the themes folder, whole or not at all.
fn publish(
    around: &Around,
    themes: &Path,
    source: &Path,
    shown: &str,
    named: Option<&str>,
) -> Result<Publication, Failure> {
    let (id, text) = read_theme(source, shown, named)?;
    let not_published = || {
        Failure::new(format!(
            "Could not publish the theme into {}.",
            themes.display()
        ))
    };
    fs::create_dir_all(themes).map_err(|_| {
        refused(
            &id,
            "could not be published. The themes directory may be full or not writable.",
        )
    })?;
    let destination = themes.join(format!("{id}.json"));
    let is_directory = || fs::symlink_metadata(&destination).is_ok_and(|info| info.is_dir());
    let directory = || {
        Failure::new(format!(
            "{} is a directory, so the theme cannot be published as \"{id}\". Move it, or pass another id with --id.",
            destination.display()
        ))
    };
    if is_directory() {
        return Err(directory());
    }
    let before = published_ids(themes);

    // Made anew, so that a link left at this name is never written through. The
    // bytes are kept as they are: one more could pass the reader's size limit.
    let staging = themes.join(format!("{id}.json.staging-{}", std::process::id()));
    let _ = fs::remove_file(&staging);
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&staging)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            Ok(file.metadata()?.ino())
        })
        .map_err(|_| not_published())?;

    // A name of its own, so that the backup of a publish that crashed stays.
    let rollback = themes.join(format!("{id}.json.rollback-{}", around.env.uuids.v4()));
    let saved = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&rollback)
        .and_then(|_| fs::rename(&destination, &rollback));
    let backup = match saved {
        Ok(()) => Some(rollback),
        Err(error) => {
            let _ = fs::remove_file(&rollback);
            if error.kind() != ErrorKind::NotFound {
                let _ = fs::remove_file(&staging);
                return Err(if is_directory() {
                    directory()
                } else {
                    not_published()
                });
            }
            None
        }
    };

    let publication = Publication {
        id,
        destination,
        written,
        backup,
    };
    if fs::rename(&staging, &publication.destination).is_err() {
        let _ = fs::remove_file(&staging);
        publication.revert();
        return Err(not_published());
    }
    let served = published_ids(themes);
    if !served.contains(&publication.id) || before.iter().any(|id| !served.contains(id)) {
        publication.revert();
        return Err(refused(
            &publication.id,
            &format!(
                "could not be published. Check the theme count and total size in {}.",
                themes.display()
            ),
        ));
    }
    Ok(publication)
}

/// A word of a command line that a shell reads back as `word`.
fn shell_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_./:=@%+,-".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

fn set(around: &Around, line: &Line) -> Result<(), Failure> {
    let typed = line.argument(0);
    let home = around.home.as_deref();
    let expand = |value: &str| paths::expand_home(value, home).display().to_string();
    let mut target = expand(js::trim(typed));
    if target.is_empty() {
        let base_dir = line.get("base-dir");
        let base_dir = base_dir.map(|dir| format!(" --base-dir {}", shell_word(dir)));
        return Err(Failure::new(format!(
            "Provide a theme id or file, or run `talia theme clear{}` to remove the theme.",
            base_dir.unwrap_or_default()
        )));
    }
    let folders = folders(around, line)?;

    // A bare id never publishes a file of that name in the current folder.
    let looks_like_path = target.to_ascii_lowercase().ends_with(".json")
        || target.contains(['/', '\\'])
        || target.starts_with('~');
    if looks_like_path {
        // Spaces are part of the path when the words name a file as typed.
        let as_typed = expand(typed);
        if around.cwd.join(&as_typed).is_file() {
            target = as_typed;
        }
    }
    let source = around.cwd.join(&target);
    let named = line.get("id");
    let is_file = looks_like_path && source.exists();
    let publication = if is_file {
        read_settings(&folders.settings)?;
        Some(publish(around, &folders.themes, &source, &target, named)?)
    } else if looks_like_path {
        return Err(Failure::new(format!("Could not read {target}.")));
    } else if named.is_some() {
        return Err(Failure::new(format!(
            "--id names a theme file's published id, but \"{target}\" is a theme id, not a file."
        )));
    } else if talia_themes::is_id(&target) {
        let built_in = rules::built_in().as_array().into_iter().flatten();
        // The mobile app's default is no theme that a web or desktop client has.
        let mut known: Vec<String> = built_in
            .filter_map(Value::as_str)
            .filter(|&id| id != talia_themes::stock())
            .map(str::to_owned)
            .collect();
        known.extend(published_ids(&folders.themes));
        known.sort();
        if !known.contains(&target) {
            return Err(Failure::new(format!(
                "No theme named \"{target}\". Available: {}. Publish one by passing a theme file instead of an id.",
                known.join(", ")
            )));
        }
        None
    } else {
        return Err(Failure::new(format!("\"{target}\" {INVALID_ID}.")));
    };

    let id = publication.as_ref().map_or(target.as_str(), |it| &it.id);
    if let Err(failure) = write_default_theme(around, &folders.settings, id) {
        if let Some(publication) = &publication {
            publication.revert();
        }
        return Err(failure);
    }
    match &publication {
        Some(publication) => {
            publication.keep();
            crate::print(&format!(
                "Published {target} as \"{id}\" and set it as the environment theme.\n"
            ));
        }
        None => crate::print(&format!(
            "Environment theme set to \"{id}\" in {}.\n",
            folders.settings.display()
        )),
    }
    Ok(())
}

fn show(around: &Around, line: &Line) -> Result<(), Failure> {
    let folders = folders(around, line)?;
    let (_, settings) = read_settings(&folders.settings)?;
    let theme = settings.get("defaultTheme").and_then(Value::as_str);
    let mut published = published_ids(&folders.themes);
    published.sort();
    crate::print(&match theme.filter(|theme| !theme.is_empty()) {
        Some(theme) => format!("Environment theme: \"{theme}\".\n"),
        None => "Environment theme: not set.\n".to_owned(),
    });
    crate::print(&if published.is_empty() {
        format!(
            "Published themes: none (publish into {}).\n",
            folders.themes.display()
        )
    } else {
        format!("Published themes: {}.\n", published.join(", "))
    });
    Ok(())
}

pub(crate) fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    match line.path.last().copied() {
        Some("set") => set(around, line),
        Some("show") => show(around, line),
        _ => {
            let folders = folders(around, line)?;
            write_default_theme(around, &folders.settings, "")?;
            crate::print(&format!(
                "Environment theme cleared in {}.\n",
                folders.settings.display()
            ));
            Ok(())
        }
    }
}
