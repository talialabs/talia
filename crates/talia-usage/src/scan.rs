//! Reading the transcripts (`usage/usageTranscriptReader.ts`). A file is read
//! again only when it has changed.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::records::{self, Names, Record};

struct Saved {
    size: u64,
    modified: i64,
    records: Arc<Vec<Record>>,
}

/// The transcripts read since the server started.
#[derive(Default)]
pub(crate) struct Library {
    files: HashMap<PathBuf, Saved>,
    names: Names,
}

/// What one folder of transcripts holds.
#[derive(Default)]
pub(crate) struct Folder {
    /// No such folder.
    pub missing: bool,
    pub files: Vec<Arc<Vec<Record>>>,
    /// Files and folders that could not be read.
    pub unread: usize,
}

fn modified(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| i64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok())
        .unwrap_or(0)
}

/// The transcripts below a folder. A linked folder comes after all others, and
/// none is walked twice.
#[derive(Default)]
struct Walk {
    seen: HashSet<PathBuf>,
    files: Vec<PathBuf>,
    links: Vec<PathBuf>,
    failed: usize,
}

impl Walk {
    fn folder(&mut self, folder: &Path) {
        let Ok(real) = fs::canonicalize(folder) else {
            self.failed += 1;
            return;
        };
        if !self.seen.insert(real) {
            return;
        }
        let Ok(entries) = fs::read_dir(folder) else {
            self.failed += 1;
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_unstable_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() {
                self.folder(&path);
            } else if name.ends_with(".jsonl") || name.ends_with(".jsonl.zst") {
                self.files.push(path);
            } else if kind.is_symlink() && path.is_dir() {
                self.links.push(path);
            }
        }
    }

    fn of(folder: &Path) -> Self {
        let mut walk = Self::default();
        walk.folder(folder);
        while let Some(link) = walk.links.pop() {
            walk.folder(&link);
        }
        walk
    }
}

fn read(path: &Path, names: &mut Names) -> io::Result<Vec<Record>> {
    let file = BufReader::new(File::open(path)?);
    let source: Box<dyn Read> = match path.to_string_lossy().ends_with(".zst") {
        true => Box::new(zstd::Decoder::with_buffer(file)?),
        false => Box::new(file),
    };
    let mut source = BufReader::with_capacity(256 * 1024, source);
    let (mut line, mut records) = (Vec::new(), Vec::new());
    while source.read_until(b'\n', &mut line)? > 0 {
        if records::may_hold(&line) {
            records::parse(&line, names, &mut records);
        }
        line.clear();
    }
    records.shrink_to_fit();
    Ok(records)
}

impl Library {
    /// The records of the transcripts below `folder` written to since `since`.
    /// Blocks.
    pub(crate) fn folder(&mut self, folder: &Path, since: i64) -> Folder {
        if !folder.try_exists().unwrap_or(true) {
            return Folder {
                missing: true,
                files: self.gone(folder, since, &HashSet::new()),
                unread: 0,
            };
        }
        let walk = Walk::of(folder);
        let mut found = Folder {
            unread: walk.failed,
            ..Folder::default()
        };
        let mut there = HashSet::new();
        for path in walk.files {
            let metadata = match fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    found.unread += 1;
                    continue;
                }
            };
            let (size, modified) = (metadata.len(), modified(&metadata));
            there.insert(path.clone());
            if !metadata.is_file() || modified < since {
                continue;
            }
            let known = self
                .files
                .get(&path)
                .filter(|saved| saved.size == size && saved.modified == modified);
            if let Some(saved) = known {
                found.files.push(Arc::clone(&saved.records));
                continue;
            }
            match read(&path, &mut self.names) {
                Ok(records) => {
                    let records = Arc::new(records);
                    found.files.push(Arc::clone(&records));
                    let saved = Saved {
                        size,
                        modified,
                        records,
                    };
                    self.files.insert(path, saved);
                }
                Err(_) => found.unread += 1,
            }
        }
        found.files.extend(self.gone(folder, since, &there));
        found
    }

    /// Transcripts that were there before: Claude deletes old ones, and what
    /// they used was used.
    fn gone(&self, folder: &Path, since: i64, there: &HashSet<PathBuf>) -> Vec<Arc<Vec<Record>>> {
        let mut gone: Vec<_> = self
            .files
            .iter()
            .filter(|(path, saved)| {
                saved.modified >= since && path.starts_with(folder) && !there.contains(*path)
            })
            .collect();
        gone.sort_unstable_by_key(|(path, _)| *path);
        gone.into_iter()
            .map(|(_, saved)| Arc::clone(&saved.records))
            .collect()
    }
}
