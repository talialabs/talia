//! The files beside the database.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::{Result, file};
use crate::settings::{self, Changes};

/// What stays behind, in words for the report. `secrets` and what the settings
/// lose are named on their own.
const LEFT_OUT: &[(&str, &str)] = &[
    (
        "userdata/client-settings.json",
        "the desktop app's own settings",
    ),
    (
        "userdata/browser-artifacts",
        "screenshots by agents; old messages still link to them there",
    ),
    ("userdata/speech", "speech models"),
    ("workflows", "workflow definitions"),
    (
        "scratch",
        "folders of threads without a project; they are used where they are",
    ),
    ("worktrees", "worktrees; they are used where they are"),
];

/// What was read for the Usage page so far, and the price list: usage of
/// transcripts that were deleted since is only here.
const USAGE: &[&str] = &[
    "usage-scan-cache-v21.json",
    "usage-scan-cache-v21.json.changes",
    // An older upstream's, which `talia-usage` still reads.
    "usage-scan-cache-v20.json",
    "usage-scan-cache-v20.json.changes",
    "usage-scan-cache-v19.json",
    "usage-scan-cache-v18.json",
    "usage-scan-cache-v17.json",
    "usage-scan-cache-v16.json",
    "usage-scan-cache-v15.json",
    "usage-scan-cache-v14.json",
    "usage-scan-cache-v13.json",
    "usage-scan-cache-v12.json",
    "usage-scan-cache-v11.json",
    "usage-scan-cache-v10.json",
    "usage-scan-cache-v9.json",
    "usage-scan-cache-v8.json",
    "usage-scan-cache-v7.json",
    "usage-scan-cache-v6.json",
    "usage-scan-cache-v5.json",
    "usage-scan-cache.json",
    "usage-antigravity-cache-v1.json",
    "usage-opencode-cache-v1.json",
    "usage-model-rates.json",
];

#[derive(Debug, Default)]
pub(crate) struct Copied {
    pub attachments: usize,
    pub settings: Changes,
    /// A settings file that is no JSON, which may hold a secret anywhere.
    pub unreadable_settings: bool,
    pub left_out: Vec<(&'static str, &'static str)>,
}

/// The size of a folder's files.
pub(crate) fn bytes_in(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => bytes_in(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |found| found.len()),
            _ => 0,
        })
        .sum()
}

/// Copies the files of a folder. They are never linked: both servers may write
/// or delete theirs. (`fs::copy` shares the blocks where the file system copies
/// on write.) What the running app removes meanwhile is skipped, and so are
/// links, which could lead anywhere.
fn copy_folder(from: &Path, to: &Path) -> Result<usize> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(file("read", from)(error)),
    };
    fs::create_dir_all(to).map_err(file("create", to))?;
    let mut copied = 0;
    for entry in entries {
        let entry = entry.map_err(file("read", from))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(file("read", &source))?;
        if kind.is_dir() {
            copied += copy_folder(&source, &target)?;
        } else if kind.is_file() {
            copied += usize::from(copy_file(&source, &target)?);
        }
    }
    Ok(copied)
}

/// `false` for a file that is not there.
fn copy_file(from: &Path, to: &Path) -> Result<bool> {
    match fs::copy(from, to) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound && !from.exists() => Ok(false),
        Err(error) => Err(file("copy", from)(error)),
    }
}

/// Copies what a thread, the settings and the look of the app need.
pub(crate) fn copy(home: &Path, from: &Path, to: &Path) -> Result<Copied> {
    let mut copied = Copied {
        attachments: copy_folder(&from.join("attachments"), &to.join("attachments"))?,
        ..Copied::default()
    };
    copy_folder(&from.join("themes"), &to.join("themes"))?;
    copy_file(&from.join("keybindings.json"), &to.join("keybindings.json"))?;
    for name in USAGE {
        copy_file(&from.join(name), &to.join(name))?;
    }
    let source = from.join("settings.json");
    match fs::read(&source) {
        Ok(bytes) => match talia_json::from_slice::<Value>(&bytes) {
            Ok(mut settings) => {
                copied.settings = settings::separate(&mut settings);
                let target = to.join("settings.json");
                let text = format!("{}\n", talia_json::stringify_pretty(&settings));
                fs::write(&target, text).map_err(file("write", &target))?;
            }
            Err(_) => copied.unreadable_settings = true,
        },
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(file("read", &source)(error)),
    }
    let is_there = |path: &PathBuf| match fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => path.is_file(),
    };
    copied.left_out = { LEFT_OUT.iter() }
        .filter(|(name, _)| is_there(&home.join(name)))
        .copied()
        .collect();
    Ok(copied)
}
