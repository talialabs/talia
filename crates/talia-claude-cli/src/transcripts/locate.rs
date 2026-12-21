//! Where the SDK looks for a session's transcript (`Et`, `eo`, `Zn`, `_l`,
//! `Is`).

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{DirEntry, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use super::{Transcripts, blocking};

/// The longest project folder name before it is cut and hashed (`$o`).
const MAX_NAME: usize = 200;

/// How much of a transcript's head and tail the folder scan reads (`Cn`).
pub(super) const WINDOW: u64 = 65_536;

/// The SDK's limit on `git worktree list`.
const WORKTREE_LIMIT: Duration = Duration::from_secs(5);

pub(super) struct Found {
    pub file: PathBuf,
    /// The folder it is in.
    pub folder: PathBuf,
    pub size: u64,
}

/// `qe`: any version of UUID, in either case.
pub(super) fn is_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// `gl`: every UTF-16 unit that is not an ASCII letter or digit becomes `-`.
fn sanitized(text: &str) -> String {
    text.encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte),
            _ => '-',
        })
        .collect()
}

/// `xTe`: Java's `String.hashCode`, its absolute value in base 36.
fn hash(text: &str) -> String {
    let value = text.encode_utf16().fold(0i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    });
    let mut value = value.unsigned_abs();
    let mut digits = Vec::new();
    loop {
        digits.extend(char::from_digit(value % 36, 36));
        value /= 36;
        if value == 0 {
            return digits.iter().rev().collect();
        }
    }
}

/// `rd`: a directory's folder name. The sanitized text is ASCII, so it is cut
/// by bytes.
fn folder_name(directory: &str) -> String {
    let name = sanitized(directory);
    if name.len() <= MAX_NAME {
        return name;
    }
    format!("{}-{}", &name[..MAX_NAME], hash(directory))
}

/// `Ze`: macOS stores names decomposed.
fn path_form(path: &str) -> String {
    if cfg!(target_os = "macos") {
        nfc(path)
    } else {
        path.to_owned()
    }
}

fn nfc(text: &str) -> String {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc()
        .normalize(text)
        .into_owned()
}

fn is_dir_readable(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok()
}

/// A directory's entries in the order Node's `readdir` gives them.
pub(super) fn sorted_entries(folder: &Path) -> io::Result<Vec<DirEntry>> {
    let mut entries = std::fs::read_dir(folder)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(DirEntry::file_name);
    Ok(entries)
}

/// The first and last [`WINDOW`] bytes of a file that is not empty.
pub(super) fn head_and_tail(file: &Path) -> Option<(String, String)> {
    let mut file = File::open(file).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut read = |from: u64| {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(from)).ok()?;
        (&mut file).take(WINDOW).read_to_end(&mut bytes).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    let head = read(0)?;
    if head.is_empty() {
        return None;
    }
    let from = meta.len().saturating_sub(WINDOW);
    let tail = if from > 0 { read(from)? } else { head.clone() };
    Some((head, tail))
}

/// The string field `key` of a line that is a JSON object.
fn line_field(line: &str, key: &str, kind: Option<&str>) -> Option<String> {
    let value = talia_json::parse(line).ok()?;
    if kind.is_some_and(|kind| value.get("type").and_then(Value::as_str) != Some(kind)) {
        return None;
    }
    value.get(key)?.as_str().map(str::to_owned)
}

/// `UM`: whether the transcript records `wanted`, a sanitized directory.
fn records(file: &Path, wanted: &str) -> bool {
    let Some((head, tail)) = head_and_tail(file) else {
        return false;
    };
    // `Nm`: the last `relocated` line wins over the first `cwd`.
    let relocated = tail
        .rsplit('\n')
        .filter(|line| {
            line.contains("\"relocatedCwd\":") && line.contains("\"type\":\"relocated\"")
        })
        .find_map(|line| line_field(line, "relocatedCwd", Some("relocated")));
    let recorded = relocated.or_else(|| {
        head.split('\n')
            .filter(|line| line.contains("\"cwd\":"))
            .find_map(|line| line_field(line, "cwd", None))
    });
    recorded.is_some_and(|directory| sanitized(&path_form(&directory)) == wanted)
}

/// `_l`: whether any transcript in the folder records the directory.
fn folder_records(folder: &Path, directory: &str) -> bool {
    let wanted = sanitized(directory);
    sorted_entries(folder).is_ok_and(|entries| {
        entries.iter().any(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry.file_name().to_string_lossy().ends_with(".jsonl")
                && records(&entry.path(), &wanted)
        })
    })
}

impl Transcripts {
    fn var(&self, name: &str) -> Option<String> {
        self.env
            .get(OsStr::new(name))
            .map(|value| value.to_string_lossy().into_owned())
    }

    /// `Ut` and `Et`.
    pub(super) fn projects(&self) -> PathBuf {
        let config = match self.var("CLAUDE_CONFIG_DIR") {
            Some(config) => config,
            None => self.home.join(".claude").to_string_lossy().into_owned(),
        };
        PathBuf::from(nfc(&config)).join("projects")
    }

    /// `$I`: the folder name the environment gives every directory.
    fn name_override(&self) -> Option<String> {
        self.var("CLAUDE_CONFIG_DIR")
            .filter(|config| !config.is_empty())?;
        let name = self.var("CLAUDE_CODE_PROJECT_DIR_NAME")?;
        let lower = name.to_ascii_lowercase();
        let device = matches!(lower.as_str(), "con" | "prn" | "aux" | "nul")
            || (lower.len() == 4
                && (lower.starts_with("com") || lower.starts_with("lpt"))
                && lower.ends_with(|c: char| c.is_ascii_digit()));
        let plain = (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
        (plain && !device).then_some(name)
    }

    /// `Zn`: the folders that may hold a directory's transcripts.
    fn folders(&self, directory: &str) -> Vec<PathBuf> {
        let projects = self.projects();
        let derived = folder_name(directory);
        let name = self.name_override().unwrap_or_else(|| derived.clone());
        let own = projects.join(&name);
        let mut folders = Vec::new();
        if is_dir_readable(&own) {
            folders.push(own.clone());
        }
        if name != derived {
            let fallback = projects.join(&derived);
            if is_dir_readable(&fallback) {
                folders.push(fallback);
            }
            return folders;
        }
        // A cut name's hash differs between Claude Code's runtimes, so every
        // folder with the same start is asked what it records.
        let sanitized = sanitized(directory);
        if sanitized.len() <= MAX_NAME {
            return folders;
        }
        let prefix = format!("{}-", &sanitized[..MAX_NAME]);
        for entry in sorted_entries(&projects).unwrap_or_default() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry.file_name().to_string_lossy().starts_with(&prefix)
                && path != own
                && folder_records(&path, directory)
            {
                folders.push(path);
            }
        }
        folders
    }

    /// The first of the folders holding the file with something in it.
    fn first_in(folders: impl IntoIterator<Item = PathBuf>, name: &str) -> Option<Found> {
        folders.into_iter().find_map(|folder| {
            let file = folder.join(name);
            let size = std::fs::metadata(&file).ok()?.len();
            (size > 0).then_some(Found { file, folder, size })
        })
    }

    /// `Ho`: every checkout of the repository the directory is in.
    async fn worktrees(&self, directory: &str) -> Vec<String> {
        let mut git = tokio::process::Command::new("git");
        git.args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor="])
            .args(["worktree", "list", "--porcelain"])
            .current_dir(directory)
            .env_clear()
            .envs(self.env.iter())
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let Ok(Ok(output)) = tokio::time::timeout(WORKTREE_LIMIT, git.output()).await else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&output.stdout)
            .split('\n')
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(path_form)
            .collect()
    }

    /// `Is`: the session's transcript, in the directory's folders, then in
    /// those of its other checkouts; without a directory, in any folder.
    pub(super) async fn find_session(
        &self,
        session_id: &str,
        directory: Option<&Path>,
    ) -> Option<Found> {
        let name = format!("{session_id}.jsonl");
        let store = self.clone();
        let Some(directory) = directory.filter(|d| !d.as_os_str().is_empty()) else {
            return blocking(move || {
                let projects = sorted_entries(&store.projects()).ok()?;
                Self::first_in(projects.iter().map(DirEntry::path), &name)
            })
            .await;
        };
        let directory = directory.to_path_buf();
        let wanted = name.clone();
        let (real, found) = blocking(move || {
            let real = std::fs::canonicalize(&directory).unwrap_or(directory);
            let real = path_form(&real.to_string_lossy());
            let found = Self::first_in(store.folders(&real), &wanted);
            (real, found)
        })
        .await;
        if found.is_some() {
            return found;
        }
        let others = self.worktrees(&real).await;
        let store = self.clone();
        blocking(move || {
            let mut seen = HashSet::new();
            others
                .iter()
                .filter(|other| **other != real)
                .flat_map(|other| store.folders(other))
                .filter(|folder| seen.insert(folder.clone()))
                .find_map(|folder| Self::first_in([folder], &name))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_directory_is_cut_and_hashed() {
        let name = folder_name(&format!("/{}", "a".repeat(250)));
        assert_eq!(
            name.len(),
            MAX_NAME + 1 + hash(&format!("/{}", "a".repeat(250))).len()
        );
        assert_eq!(folder_name("/home/a_b.c"), "-home-a-b-c");
    }
}
