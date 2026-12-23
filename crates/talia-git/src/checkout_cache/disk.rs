//! The files of the cache. All of it blocks, and every delete and rename of
//! the cache is here.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use icu_normalizer::ComposingNormalizerBorrowed;
use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, utimensat};

use super::index_stat::{EntryStat, Kind, ParsedIndex, parse_index, restat_index};

/// The folder of a cached checkout's files, its index, and the times of its
/// folders.
pub const FILES: &str = "files";
pub const INDEX: &str = "index";
const DIRECTORIES: &str = "directories";
/// What a cached folder is dated back to, in seconds since 1970.
const BACKDATED: i64 = 1_000_000;
const STAT_THREADS: usize = 4;

/// The same name on a volume that ignores case and normalization, such as
/// macOS's default.
pub fn fold_case(name: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(name)
        .to_lowercase()
}

/// Every folder that holds one of `paths`, including the root as "".
pub fn parent_directories<'a>(paths: impl IntoIterator<Item = &'a str>) -> BTreeSet<&'a str> {
    let mut directories = BTreeSet::from([""]);
    for path in paths {
        let mut end = path.len();
        while let Some(slash) = path[..end].rfind('/').filter(|slash| *slash > 0) {
            if !directories.insert(&path[..slash]) {
                break;
            }
            end = slash;
        }
    }
    directories
}

fn under(root: &Path, relative: &str) -> PathBuf {
    if relative.is_empty() {
        root.to_owned()
    } else {
        root.join(relative)
    }
}

/// The stat data of the files under `root`, `None` for one that is not there.
fn stat_entries(root: &Path, paths: &[&str]) -> io::Result<Vec<Option<EntryStat>>> {
    let stat = |path: &&str| match fs::symlink_metadata(root.join(path)) {
        Ok(metadata) => Ok(Some(EntryStat::of(&metadata))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    let chunk = paths.len().div_ceil(STAT_THREADS).max(512);
    std::thread::scope(|scope| {
        let threads: Vec<_> = paths
            .chunks(chunk)
            .map(|paths| {
                scope.spawn(move || paths.iter().map(stat).collect::<io::Result<Vec<_>>>())
            })
            .collect();
        let mut stats = Vec::with_capacity(paths.len());
        for thread in threads {
            let part = thread.join().map_err(|_| io::Error::other("stat failed"))?;
            stats.extend(part?);
        }
        Ok(stats)
    })
}

/// What a rewritten index was read from.
pub struct Restated {
    pub parsed: ParsedIndex,
    pub stats: Vec<Option<EntryStat>>,
}

impl Restated {
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.parsed.entries.iter().map(|entry| entry.path.as_str())
    }

    /// The paths that are folders on disk.
    pub fn folders(&self) -> impl Iterator<Item = &str> {
        self.paths()
            .zip(&self.stats)
            .filter(|(_, stat)| stat.is_some_and(|stat| stat.kind == Kind::Directory))
            .map(|(path, _)| path)
    }
}

/// `name.t3-<id>` beside `name`.
pub fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

/// Writes `target` from the index at `source` with the stat data of the files
/// under `root`. `None` when the index or the files cannot be trusted. The
/// new index takes its name in one step.
pub fn restate(
    source: &Path,
    target: &Path,
    root: &Path,
    verify: bool,
    id: &str,
) -> io::Result<Option<Restated>> {
    let Some(parsed) = parse_index(fs::read(source)?) else {
        return Ok(None);
    };
    let paths: Vec<&str> = parsed.entries.iter().map(|e| e.path.as_str()).collect();
    let stats = stat_entries(root, &paths)?;
    let Some(bytes) = restat_index(&parsed, &stats, verify) else {
        return Ok(None);
    };
    let temporary = beside(target, &format!(".t3-{id}"));
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, target)?;
    Ok(Some(Restated { parsed, stats }))
}

/// Puts an index made under another name in its place.
pub fn publish(temporary: &Path, index: &Path) -> io::Result<()> {
    fs::rename(temporary, index)
}

/// Sets both times of a folder or file, never through a link.
fn set_times(path: &Path, seconds: i64, nanoseconds: i64) -> io::Result<()> {
    let time = Timespec {
        tv_sec: seconds,
        tv_nsec: nanoseconds as _,
    };
    let times = Timestamps {
        last_access: time,
        last_modification: time,
    };
    Ok(utimensat(CWD, path, &times, AtFlags::SYMLINK_NOFOLLOW)?)
}

/// Marks a folder as used `now`, in milliseconds. A failure changes nothing
/// that matters.
pub fn touch(path: &Path, now: i64) {
    let nanoseconds = now.rem_euclid(1000) * 1_000_000;
    if let Err(error) = set_times(path, now.div_euclid(1000), nanoseconds) {
        tracing::debug!(%error, path = %path.display(), "could not touch a cache folder");
    }
}

/// When a file or folder last changed, in milliseconds since 1970.
pub fn modified(path: &Path) -> io::Result<i64> {
    let time = fs::metadata(path)?.modified()?;
    Ok(time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    }))
}

/// The names in a folder, in order.
pub fn names(folder: &Path) -> io::Result<Vec<OsString>> {
    let mut names = fs::read_dir(folder)?
        .map(|entry| Ok(entry?.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

fn directory_times(root: &Path, directories: &[&str]) -> Vec<String> {
    directories
        .iter()
        .map(
            |directory| match fs::symlink_metadata(under(root, directory)) {
                Ok(metadata) => {
                    let nanoseconds = i128::from(metadata.mtime()) * 1_000_000_000
                        + i128::from(metadata.mtime_nsec());
                    nanoseconds.to_string()
                }
                Err(_) => "missing".to_owned(),
            },
        )
        .collect()
}

/// Dates the folders of a new entry back and records their times. Adding or
/// removing a file changes its folder's time, so this catches files the index
/// lacks. `false` when two folders differ only in case: they share one
/// spelling on such a disk, which depends on history.
pub fn record_directories(entry: &Path, restated: &Restated) -> io::Result<bool> {
    let mut directories = parent_directories(restated.paths());
    directories.extend(restated.folders());
    let folded: BTreeSet<String> = directories.iter().map(|d| fold_case(d)).collect();
    if folded.len() != directories.len() {
        return Ok(false);
    }
    let list: Vec<&str> = directories.into_iter().collect();
    let root = entry.join(FILES);
    // Backdated, so that any later change moves the time even with a coarse
    // clock.
    for directory in &list {
        set_times(&under(&root, directory), BACKDATED, 0)?;
    }
    let times = directory_times(&root, &list);
    let mut record = String::new();
    for (time, directory) in times.iter().zip(&list) {
        record.push_str(time);
        record.push('\0');
        record.push_str(directory);
        record.push('\0');
    }
    fs::write(entry.join(DIRECTORIES), record)?;
    Ok(true)
}

/// Whether no folder of a cached checkout has gained or lost anything.
pub fn directories_unchanged(entry: &Path) -> bool {
    let Ok(record) = fs::read_to_string(entry.join(DIRECTORIES)) else {
        return false;
    };
    let mut fields: Vec<&str> = record.split('\0').collect();
    fields.pop();
    let (times, directories): (Vec<&str>, Vec<&str>) = fields
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[time, directory]| (time, directory))
        .unzip();
    !directories.is_empty() && directory_times(&entry.join(FILES), &directories) == times
}

/// Removes a file, a link itself, or a folder with all in it.
fn remove(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Removes what the cache made itself, such as an index file or a half built
/// checkout.
pub fn remove_if_there(path: &Path) {
    if let Err(error) = remove(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %path.display(), "could not remove a cache file");
    }
}

/// Renamed first, so that nothing clones a half deleted checkout; deleting a
/// large one takes seconds.
pub fn discard(target: &Path, id: &str) {
    let trashed = beside(target, &format!(".trash-{id}"));
    if fs::rename(target, &trashed).is_ok() {
        remove_if_there(&trashed);
    }
}

/// Removes a leftover of a crash, once nothing can still be at work in it.
pub fn remove_if_abandoned(target: &Path, maximum_age: i64, now: i64) {
    if modified(target).is_ok_and(|changed| now.saturating_sub(changed) > maximum_age) {
        remove_if_there(target);
    }
}
