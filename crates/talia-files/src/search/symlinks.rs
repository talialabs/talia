//! Symlinks, which the engine does not index: they are read from the folders
//! it did index, without descending into them, and kept only when they lead
//! somewhere inside the workspace. Everything here blocks.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;

use super::results::{Entry, Kind};
use crate::errno::{lossy, native_realpath};
use crate::node_path;

/// A folder changed this recently is read again next time whatever its stamp.
pub(crate) const STAMP_SETTLE_MS: i64 = 2_000;

/// A folder's identity and change times, taken before it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    device: u64,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[derive(Debug)]
pub(crate) struct ScannedDirectory {
    pub directory: String,
    pub links: Vec<Entry>,
    /// Every symlink in the folder, also those that leave the workspace.
    pub link_paths: Vec<String>,
    /// A repository of its own, whose ignore rules own what is below it.
    pub is_repository: bool,
    pub ignore_file: Option<String>,
    /// A later scan reuses this read while the stamp still matches.
    stamp: Option<Stamp>,
}

pub(crate) type Folders = HashMap<String, Arc<ScannedDirectory>>;

fn stamp(path: &str, settled_before: i64) -> Option<Stamp> {
    let info = std::fs::metadata(path).ok()?;
    let millis = |seconds: i64, nanos: i64| seconds * 1000 + nanos / 1_000_000;
    let newest =
        millis(info.mtime(), info.mtime_nsec()).max(millis(info.ctime(), info.ctime_nsec()));
    (newest < settled_before).then(|| Stamp {
        device: info.dev(),
        inode: info.ino(),
        modified: (info.mtime(), info.mtime_nsec()),
        changed: (info.ctime(), info.ctime_nsec()),
    })
}

fn scan_directory(
    cwd: &str,
    root: &str,
    directory: &str,
    taken: Option<Stamp>,
) -> ScannedDirectory {
    let mut scanned = ScannedDirectory {
        directory: directory.to_owned(),
        links: Vec::new(),
        link_paths: Vec::new(),
        is_repository: false,
        ignore_file: None,
        stamp: None,
    };
    let Ok(read) = std::fs::read_dir(node_path::join(cwd, directory)) else {
        return scanned;
    };
    let mut children: Vec<_> = read.filter_map(Result::ok).collect();
    // As Node lists a folder: by the bytes of the names.
    children.sort_by_key(std::fs::DirEntry::file_name);
    let mut readable = true;
    for child in children {
        let name = lossy(child.file_name().as_ref());
        let Ok(kind) = child.file_type() else {
            continue;
        };
        if name == ".git" {
            scanned.is_repository = true;
        }
        let path = if directory.is_empty() {
            name.clone()
        } else {
            format!("{directory}/{name}")
        };
        if name == ".ignore" && kind.is_file() {
            scanned.ignore_file = std::fs::read(child.path())
                .ok()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            readable &= scanned.ignore_file.is_some();
        }
        if !kind.is_symlink() {
            continue;
        }
        scanned.link_paths.push(path.clone());
        let absolute = node_path::join(cwd, &path);
        let Ok(real) = native_realpath(&absolute) else {
            continue;
        };
        let Ok(target) = std::fs::metadata(&absolute) else {
            continue;
        };
        let relative = node_path::relative(root, &real);
        if relative == ".."
            || relative.starts_with("../")
            || relative.split('/').any(|part| part == ".git")
        {
            continue;
        }
        let kind = if target.is_dir() {
            Kind::Directory
        } else if target.is_file() {
            Kind::File
        } else {
            continue;
        };
        scanned.links.push(Entry { path, kind });
    }
    scanned.stamp = taken.filter(|_| readable);
    scanned
}

/// Reads `directories`, reusing from `previous` those whose stamp is as it
/// was. A folder holding a link or an `.ignore` file is always read again: a
/// link's target and the file's rules change without touching the folder.
pub(crate) fn read_folders(
    cwd: &str,
    root: &str,
    directories: &[String],
    previous: Option<&Folders>,
    settled_before: i64,
) -> Vec<Arc<ScannedDirectory>> {
    directories
        .iter()
        .map(|directory| {
            let taken = stamp(&node_path::join(cwd, directory), settled_before);
            match previous.and_then(|folders| folders.get(directory)) {
                Some(cached)
                    if taken.is_some()
                        && cached.stamp == taken
                        && cached.link_paths.is_empty()
                        && cached.ignore_file.is_none() =>
                {
                    Arc::clone(cached)
                }
                _ => Arc::new(scan_directory(cwd, root, directory, taken)),
            }
        })
        .collect()
}

/// Whether `path` is below `directory`; everything is below the root.
pub(crate) fn is_below(path: &str, directory: &str) -> bool {
    directory.is_empty()
        || path
            .strip_prefix(directory)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// What one scan of the links found.
#[derive(Debug)]
pub(crate) struct Scan {
    pub entries: Vec<Entry>,
    pub link_paths: Arc<HashSet<String>>,
    pub index_complete: bool,
    pub folders: Arc<Folders>,
}
