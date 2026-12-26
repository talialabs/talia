//! The files beside the database.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::access::{self, Access};
use crate::antigravity::{self, Antigravity};
use crate::error::{Result, file};
use crate::not_here;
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
pub(crate) const USAGE: &[&str] = &[
    "usage-scan-cache-v21.json",
    "usage-scan-cache-v21.json.changes",
    antigravity::USAGE,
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
    "usage-opencode-cache-v1.json",
    "usage-model-rates.json",
];

#[derive(Debug, Default)]
pub(crate) struct Copied {
    pub attachments: usize,
    pub settings: Changes,
    /// Of [`Access`], what the settings and the names of the secrets say.
    pub access: Access,
    /// A settings file that is no JSON, which may hold a secret anywhere.
    pub unreadable_settings: bool,
    pub left_out: Vec<(&'static str, &'static str)>,
    /// Files of threads and themes that could not be copied, and why.
    pub not_copied: Vec<(PathBuf, String)>,
    pub antigravity: Antigravity,
    /// Accounts of Codex whose login stays behind.
    pub codex_accounts: Vec<String>,
    /// Settings that this talia does not have, by their place.
    pub unknown_settings: Vec<String>,
    /// The accounts by id, with the agent of each that talia cannot run.
    pub accounts: BTreeMap<String, Option<String>>,
}

pub(crate) const GONE: &str = "deleted while the import ran";
pub(crate) const CLOSED: &str = "you may not read it";

/// What the source has, or had, and the copy does not.
#[derive(Debug, Default)]
pub(crate) struct Skipped {
    /// The running app deleted them after they were listed.
    pub gone: Vec<PathBuf>,
    /// The person that imports may not read them.
    pub closed: Vec<PathBuf>,
    /// Links, which could lead anywhere, and what is neither file nor folder.
    pub special: Vec<PathBuf>,
}

impl Skipped {
    pub fn in_words(self) -> impl Iterator<Item = (PathBuf, String)> {
        let of = |paths: Vec<PathBuf>, why: &'static str| {
            paths.into_iter().map(move |path| (path, why.to_owned()))
        };
        of(self.gone, GONE)
            .chain(of(self.closed, CLOSED))
            .chain(of(self.special, "a link or no plain file"))
    }
}

/// The files in the folder of attachments, below it. The rows that name them
/// are copied first, so one that is deleted meanwhile is missing in the copy.
pub(crate) fn attachments(state: &Path) -> Vec<PathBuf> {
    let root = state.join(ATTACHMENTS);
    let (mut found, mut folders) = (Vec::new(), vec![root.clone()]);
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(kind) if kind.is_file() => {
                    let path = entry.path();
                    found.extend(path.strip_prefix(&root).map(Path::to_owned));
                }
                _ => {}
            }
        }
    }
    found.sort();
    found
}

const ATTACHMENTS: &str = "attachments";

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
/// on write.)
pub(crate) fn copy_folder(from: &Path, to: &Path, skipped: &mut Skipped) -> Result<usize> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            skipped.closed.push(from.to_owned());
            return Ok(0);
        }
        Err(error) => return Err(file("read", from)(error)),
    };
    fs::create_dir_all(to).map_err(file("create", to))?;
    let mut copied = 0;
    for entry in entries {
        let entry = entry.map_err(file("read", from))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(file("read", &source))?;
        if kind.is_dir() {
            copied += copy_folder(&source, &target, skipped)?;
        } else if kind.is_file() {
            copied += usize::from(copy_file(&source, &target, skipped)?);
        } else {
            skipped.special.push(source);
        }
    }
    Ok(copied)
}

/// `false` for a file that is not there.
pub(crate) fn copy_file(from: &Path, to: &Path, skipped: &mut Skipped) -> Result<bool> {
    match fs::copy(from, to) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound && !from.exists() => {
            skipped.gone.push(from.to_owned());
            Ok(false)
        }
        Err(error)
            if error.kind() == ErrorKind::PermissionDenied && fs::File::open(from).is_err() =>
        {
            skipped.closed.push(from.to_owned());
            Ok(false)
        }
        Err(error) => Err(file("copy", from)(error)),
    }
}

/// Copies what a thread, the settings and the look of the app need from the
/// state folder `from` to `to`, which will be at `place`. `listed` are the
/// attachments there were before the database was copied.
pub(crate) fn copy(
    home: &Path,
    from: &Path,
    to: &Path,
    place: &Path,
    listed: &[PathBuf],
) -> Result<Copied> {
    let mut skipped = Skipped::default();
    let mut copied = Copied {
        attachments: copy_folder(&from.join(ATTACHMENTS), &to.join(ATTACHMENTS), &mut skipped)?,
        ..Copied::default()
    };
    let (source, target) = (from.join(ATTACHMENTS), to.join(ATTACHMENTS));
    for name in listed {
        let path = source.join(name);
        if !path.exists() && !target.join(name).exists() && !skipped.gone.contains(&path) {
            skipped.gone.push(path);
        }
    }
    copy_folder(&from.join("themes"), &to.join("themes"), &mut skipped)?;
    // None of these has to be there.
    let mut may_be_missing = Skipped::default();
    for name in ["keybindings.json"].iter().chain(USAGE) {
        copy_file(&from.join(name), &to.join(name), &mut may_be_missing)?;
    }
    may_be_missing.gone.clear();
    skipped.closed.append(&mut may_be_missing.closed);
    copied.not_copied = skipped.in_words().collect();
    move_usage(from, to, place)?;
    let source = from.join("settings.json");
    let mut settings = None;
    match fs::read(&source) {
        Ok(bytes) => match talia_json::from_slice::<Value>(&bytes) {
            Ok(mut read) => {
                copied.access = access::of_files(from, &read);
                copied.settings = settings::separate(&mut read);
                let target = to.join("settings.json");
                let text = format!("{}\n", talia_json::stringify_pretty(&read));
                fs::write(&target, text).map_err(file("write", &target))?;
                copied.codex_accounts = settings::codex_accounts(&read);
                copied.unknown_settings = not_here::settings(&read);
                copied.accounts = not_here::accounts(&read);
                settings = Some(read);
            }
            Err(_) => {
                copied.access = access::of_files(from, &Value::Null);
                copied.unreadable_settings = true;
            }
        },
        Err(error) if error.kind() == ErrorKind::NotFound => {
            copied.access = access::of_files(from, &Value::Null);
        }
        Err(error) => return Err(file("read", &source)(error)),
    }
    copied.antigravity = antigravity::copy(from, to, settings.as_ref())?;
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

/// What was read of Antigravity's conversations counts for their copies.
fn move_usage(from: &Path, to: &Path, place: &Path) -> Result<()> {
    let saved = to.join(antigravity::USAGE);
    let text = match fs::read(&saved) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(file("read", &saved)(error)),
    };
    match antigravity::moved_usage(&text, from, place) {
        Some(moved) => fs::write(&saved, moved).map_err(file("write", &saved)),
        None => Ok(()),
    }
}
