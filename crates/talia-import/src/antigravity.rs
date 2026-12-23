//! The conversations of Antigravity. `agy` keeps them and the login of its
//! account below the state folder, in a profile for each account:
//!
//! ```text
//! providers/antigravity/<sha256 of the instance's id>/antigravity-acp/
//!   conversations/<id>.db     a conversation; with its log while it is open
//!   conversations/<id>.meta   its folder, from releases before 1.5
//!   annotations/<id>.pbtxt
//!   brain/<id>/               what it wrote and what its subagents said
//!   acp_token.json, antigravity-oauth-token...   the login
//! ```
//!
//! Upstream names the files of a conversation in `removeAntigravitySessionFiles`
//! (`AntigravitySessionFiles.ts`). Only these are copied, and nothing else in a
//! profile is opened. talia names the profiles as upstream does, so each
//! conversation is found in the same place below talia's own state folder.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use talia_store::rusqlite::ErrorCode;

use crate::error::{Error, Result, file, in_full};
use crate::files::{self, Skipped};
use crate::source;

const PROFILES: &str = "providers/antigravity";
/// Folder below a profile that `agy` is given for its data.
const APP_DATA: &str = "antigravity-acp";
const DRIVER: &str = "antigravity";

/// Where a login is kept. Looked for, never opened.
const LOGINS: &[&str] = &[
    "acp_token.json",
    "antigravity-oauth-token",
    "antigravity-oauth-token-unified",
];

const UNKNOWN: &str = "talia does not know what this is";

/// What was read of the conversations for the Usage page so far.
pub(crate) const USAGE: &str = "usage-antigravity-cache-v1.json";

/// What became of Antigravity's profiles.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Antigravity {
    /// Copied, with those of subagents.
    pub conversations: usize,
    /// Accounts to sign in to again, by name.
    pub sign_in: Vec<String>,
    /// What belongs to conversations and could not be copied, and why.
    pub not_copied: Vec<(PathBuf, String)>,
}

/// Whether a file or folder of `agy` may be named so (upstream's `NATIVE_ID`).
fn is_id(name: &str) -> bool {
    (1..=64).contains(&name.len()) && { name.bytes() }
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// One profile and what of it is copied, each path from `data` on.
struct Profile {
    key: String,
    data: PathBuf,
    databases: Vec<PathBuf>,
    files: Vec<PathBuf>,
    folders: Vec<PathBuf>,
    /// In a place for conversations and not copied, and why.
    others: Vec<(PathBuf, &'static str)>,
}

#[derive(Clone, Copy)]
enum Part {
    Database,
    File,
    Folder,
    /// Goes with a database.
    Beside,
    Unknown,
}

fn in_conversations(name: &str, kind: fs::FileType) -> Part {
    if !kind.is_file() {
        return Part::Unknown;
    }
    let (stem, end) = name.rsplit_once('.').unwrap_or((name, ""));
    match end {
        "db" if is_id(stem) => Part::Database,
        "meta" if is_id(stem) => Part::File,
        "db-wal" | "db-shm" | "db-journal" if is_id(stem) => Part::Beside,
        _ => Part::Unknown,
    }
}

fn in_annotations(name: &str, kind: fs::FileType) -> Part {
    let id = name.strip_suffix(".pbtxt");
    if kind.is_file() && id.is_some_and(is_id) {
        Part::File
    } else {
        Part::Unknown
    }
}

fn in_brain(name: &str, kind: fs::FileType) -> Part {
    if kind.is_dir() && is_id(name) {
        Part::Folder
    } else {
        Part::Unknown
    }
}

const PLACES: &[(&str, fn(&str, fs::FileType) -> Part)] = &[
    ("conversations", in_conversations),
    ("annotations", in_annotations),
    ("brain", in_brain),
];

/// The entries of a folder in the order of their names; none where there is no
/// folder.
fn entries(folder: &Path) -> Result<Vec<(String, fs::FileType)>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(file("read", folder)(error)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(file("read", folder))?;
        let kind = entry.file_type().map_err(file("read", &entry.path()))?;
        found.push((entry.file_name().to_string_lossy().into_owned(), kind));
    }
    found.sort_by(|(a, _), (b, _)| a.cmp(b));
    Ok(found)
}

/// Whether there is something else than a folder at `path`. `agy` makes no links
/// in a profile; one could lead to the login, or anywhere.
fn is_no_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|found| !found.is_dir())
}

impl Profile {
    fn look(state: &Path, key: String) -> Result<Self> {
        let data = state.join(PROFILES).join(&key).join(APP_DATA);
        let mut profile = Self {
            key,
            data,
            databases: Vec::new(),
            files: Vec::new(),
            folders: Vec::new(),
            others: Vec::new(),
        };
        if is_no_folder(&profile.data) {
            profile.others.push((PathBuf::new(), UNKNOWN));
            return Ok(profile);
        }
        for (place, part_of) in PLACES {
            let folder = profile.data.join(place);
            if is_no_folder(&folder) {
                profile.others.push((PathBuf::from(place), UNKNOWN));
                continue;
            }
            let found = match entries(&folder) {
                Err(Error::File { source, .. }) if source.kind() == ErrorKind::PermissionDenied => {
                    profile.others.push((PathBuf::from(place), files::CLOSED));
                    continue;
                }
                found => found?,
            };
            for (name, kind) in found {
                let path = Path::new(place).join(&name);
                match part_of(&name, kind) {
                    Part::Database => profile.databases.push(path),
                    Part::File => profile.files.push(path),
                    Part::Folder => profile.folders.push(path),
                    Part::Beside => {}
                    Part::Unknown => profile.others.push((path, UNKNOWN)),
                }
            }
        }
        Ok(profile)
    }

    fn had_login(&self) -> bool {
        let is_there = |name: &&str| self.data.join(name).symlink_metadata().is_ok();
        LOGINS.iter().any(|name| is_there(&name))
    }

    fn bytes(&self) -> u64 {
        let size = |path: &PathBuf| fs::metadata(self.data.join(path)).map_or(0, |it| it.len());
        let databases = self.databases.iter().map(|path| {
            let log = path.with_extension("db-wal");
            size(path) + size(&log)
        });
        let folders = { self.folders.iter() }.map(|path| files::bytes_in(&self.data.join(path)));
        databases.sum::<u64>() + self.files.iter().map(size).sum::<u64>() + folders.sum::<u64>()
    }
}

/// The names of the profiles of a state folder, and what else is there. A profile
/// may be a link: a person may have put it on another disk.
fn keys(state: &Path) -> Result<(Vec<String>, Vec<String>)> {
    let profiles = state.join(PROFILES);
    let is_key = |name: &str| name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit());
    let found = entries(&profiles)?.into_iter().map(|(name, _)| name);
    Ok(found.partition(|name| is_key(name) && profiles.join(name).is_dir()))
}

fn profiles(state: &Path) -> Result<Vec<Profile>> {
    { keys(state)?.0.into_iter() }
        .map(|key| Profile::look(state, key))
        .collect()
}

/// How much [`copy`] copies.
pub(crate) fn bytes(state: &Path) -> Result<u64> {
    Ok(profiles(state)?.iter().map(Profile::bytes).sum())
}

fn private_folder(path: &Path) -> Result<()> {
    let made = fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path);
    made.map_err(file("create", path))
}

/// Whether writing the copy failed, rather than reading what is copied.
fn is_ours(error: &Error) -> bool {
    match error {
        Error::Copy { source, .. } => matches!(
            source.sqlite_error_code(),
            Some(ErrorCode::DiskFull | ErrorCode::SystemIoFailure)
        ),
        Error::File { what, .. } => *what != "read",
        _ => false,
    }
}

/// Copies one conversation. Its app may be writing it.
fn copy_database(from: &Path, to: &Path) -> Result<()> {
    source::copy_agent_database(from, to)?;
    let read = fs::metadata(from).map_err(file("read", from))?;
    // The Usage page dates what has no time of its own by the file's.
    let modified = read.modified().map_err(file("read", from))?;
    let copy = fs::File::options().write(true).open(to);
    copy.and_then(|copy| copy.set_modified(modified))
        .and_then(|()| {
            let mode = read.permissions().mode() & 0o700;
            fs::set_permissions(to, fs::Permissions::from_mode(mode))
        })
        .map_err(file("prepare", to))
}

/// Copies the conversations of every profile below the state folder `from`,
/// also those of accounts that the app no longer has: their usage counts.
pub(crate) fn copy(from: &Path, to: &Path, settings: Option<&Value>) -> Result<Antigravity> {
    let mut copied = Antigravity::default();
    for name in keys(from)?.1 {
        let path = from.join(PROFILES).join(name);
        copied.not_copied.push((path, UNKNOWN.to_owned()));
    }
    for profile in profiles(from)? {
        let source = &profile.data;
        let target = to.join(PROFILES).join(&profile.key).join(APP_DATA);
        for (path, why) in &profile.others {
            // Without the slash that an empty path would add.
            let path = source.join(path).components().collect();
            copied.not_copied.push((path, (*why).to_owned()));
        }
        for path in [&profile.databases, &profile.files, &profile.folders]
            .into_iter()
            .flatten()
        {
            if let Some(place) = target.join(path).parent() {
                private_folder(place)?;
            }
        }
        for path in &profile.databases {
            let (from, to) = (source.join(path), target.join(path));
            match copy_database(&from, &to) {
                Ok(()) => copied.conversations += 1,
                Err(error) if is_ours(&error) => return Err(error),
                Err(error) => {
                    remove_half(&to)?;
                    let why = if from.exists() {
                        in_full(&error)
                    } else {
                        files::GONE.to_owned()
                    };
                    copied.not_copied.push((from, why));
                }
            }
        }
        let mut skipped = Skipped::default();
        for path in &profile.files {
            files::copy_file(&source.join(path), &target.join(path), &mut skipped)?;
        }
        for path in &profile.folders {
            files::copy_folder(&source.join(path), &target.join(path), &mut skipped)?;
        }
        copied.not_copied.extend(skipped.in_words());
        if profile.had_login() || !profile.databases.is_empty() {
            copied.sign_in.extend(account(&profile.key, settings));
        }
    }
    Ok(copied)
}

fn remove_half(copy: &Path) -> Result<()> {
    match fs::remove_file(copy) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(file("remove", copy)(error)),
        _ => Ok(()),
    }
}

fn key_of(id: &str) -> String {
    let hash = Sha256::digest(id.as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The name of the account whose profile this is, if it signs in with Google:
/// a key in the settings is among the secrets that the report names.
fn account(key: &str, settings: Option<&Value>) -> Option<String> {
    let instances = settings.and_then(|settings| settings.get("providerInstances")?.as_object());
    let none = Map::new();
    let configured = instances.unwrap_or(&none).iter().find(|(id, instance)| {
        instance.get("driver").and_then(Value::as_str) == Some(DRIVER) && key_of(id) == key
    });
    let Some((id, instance)) = configured else {
        // The first account needs no entry.
        return (key_of(DRIVER) == key).then(|| "Antigravity".to_owned());
    };
    let text = |value: Option<&Value>| {
        let text = value.and_then(Value::as_str).unwrap_or("").trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let method = instance.get("config").and_then(|it| it.get("authMethod"));
    let has_key = matches!(
        text(method).as_deref(),
        Some("gemini-api-key" | "agent-platform")
    );
    let name = text(instance.get("displayName")).unwrap_or_else(|| {
        if id == DRIVER {
            "Antigravity".to_owned()
        } else {
            id.clone()
        }
    });
    (!has_key).then_some(name)
}

/// [`USAGE`] for the copy: what it says of a conversation is kept under its
/// path, and talia forgets those outside the folders it reads. `None` when
/// there is nothing to change.
pub(crate) fn moved_usage(text: &[u8], from: &Path, to: &Path) -> Option<Vec<u8>> {
    let mut document = talia_json::from_slice::<Value>(text).ok()?;
    let databases = document.get_mut("databases")?.as_object_mut()?;
    let to = to.join(PROFILES);
    // They are saved with links resolved. A profile that is gone may count still.
    let all = from.join(PROFILES);
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    for key in keys(from).unwrap_or_default().0 {
        moves.extend(fs::canonicalize(all.join(&key)).map(|found| (found, to.join(&key))));
    }
    moves.extend(fs::canonicalize(&all).map(|found| (found, to.clone())));
    moves.push((all, to));
    let moved = |path: &str| {
        let path = Path::new(path);
        let new =
            { moves.iter() }.find_map(|(old, new)| Some(new.join(path.strip_prefix(old).ok()?)));
        new?.to_str().map(str::to_owned)
    };
    *databases = std::mem::take(databases)
        .into_iter()
        .map(|(path, saved)| (moved(&path).unwrap_or(path), saved))
        .collect();
    talia_json::to_string(&document)
        .ok()
        .map(String::into_bytes)
}
