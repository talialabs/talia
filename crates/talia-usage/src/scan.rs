//! Reading the transcripts (`usage/usageTranscriptReader.ts`). A file is read
//! again only when it has changed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::antigravity;
use crate::opencode;
use crate::records::{Format, Names, Provider, Record};
use crate::store::Known;

pub(crate) struct Saved {
    pub size: u64,
    pub modified: i64,
    pub read: Arc<Transcript>,
}

/// What one transcript held.
pub(crate) struct Transcript {
    pub records: Vec<Record>,
    /// When the lines that could not be counted were written.
    pub malformed: Vec<i64>,
}

/// What was read of the transcripts, also in earlier runs.
#[derive(Default)]
pub(crate) struct Library {
    pub files: HashMap<(Provider, PathBuf), Saved>,
    /// Where the folders were found, by the path they are asked for with.
    pub sources: BTreeMap<(Provider, PathBuf), Known>,
    /// The start of the earliest window that all of a source was read for.
    pub covered: BTreeMap<String, i64>,
    databases: opencode::Databases,
    pub conversations: antigravity::Databases,
    pub names: Names,
    /// Whether the earlier runs' files were read.
    pub loaded: bool,
    /// Whether there is something to save.
    pub changed: bool,
}

/// What one folder of transcripts holds.
#[derive(Default)]
pub(crate) struct Folder {
    /// No such folder.
    pub missing: bool,
    /// The first of its roots, where transcripts in use are, is not there.
    pub primary_missing: bool,
    pub files: Vec<Arc<Transcript>>,
    /// Files and folders that could not be read.
    pub unread: usize,
    /// What a reader of a database says of what it could not read.
    pub note: Option<&'static str>,
}

pub(crate) fn modified(metadata: &fs::Metadata) -> i64 {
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
    /// The only name of a transcript; none for any `.jsonl` or `.jsonl.zst`.
    name: Option<&'static str>,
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
            } else if match self.name {
                Some(only) => name == only,
                None => name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"),
            } {
                self.files.push(path);
            } else if kind.is_symlink() && path.is_dir() {
                self.links.push(path);
            }
        }
    }

    fn of(folder: &Path, name: Option<&'static str>) -> Self {
        let mut walk = Self {
            name,
            ..Self::default()
        };
        walk.folder(folder);
        while let Some(link) = walk.links.pop() {
            walk.folder(&link);
        }
        walk
    }
}

fn read(path: &Path, provider: Provider, names: &mut Names) -> io::Result<Transcript> {
    let file = BufReader::new(File::open(path)?);
    let source: Box<dyn Read> = match path.to_string_lossy().ends_with(".zst") {
        true => Box::new(zstd::Decoder::with_buffer(file)?),
        false => Box::new(file),
    };
    let mut source = BufReader::with_capacity(256 * 1024, source);
    let (mut line, mut records) = (Vec::new(), Vec::new());
    let mut format = Format::of(provider);
    while source.read_until(b'\n', &mut line)? > 0 {
        if format.may_hold(&line) {
            format.feed(&line, names, &mut records);
        }
        line.clear();
    }
    if provider == Provider::Grok {
        records = merged_within(records);
    }
    records.shrink_to_fit();
    Ok(Transcript {
        records,
        malformed: format.malformed(),
    })
}

/// `dedupeWithinFile`: copies in one transcript are one record.
fn merged_within(records: Vec<Record>) -> Vec<Record> {
    let mut kept: Vec<Record> = Vec::with_capacity(records.len());
    let mut first: HashMap<Box<str>, usize> = HashMap::new();
    for record in records {
        if let Some(key) = &record.key {
            if let Some(held) = first.get(key).and_then(|at| kept.get_mut(*at)) {
                held.merge(&record);
                continue;
            }
            first.insert(key.clone(), kept.len());
        }
        kept.push(record);
    }
    kept
}

impl Library {
    /// Antigravity's conversation folders, read together. Blocks.
    pub(crate) fn conversations(
        &mut self,
        roots: &[PathBuf],
        since: i64,
        keep_since: i64,
    ) -> Vec<Folder> {
        antigravity::read(
            roots,
            since,
            keep_since,
            &mut self.conversations,
            &mut self.names,
        )
    }

    /// What was read before of those folders, where it says anything.
    pub(crate) fn remembered_conversations(
        &mut self,
        roots: &[PathBuf],
        since: i64,
    ) -> Option<Vec<Folder>> {
        antigravity::remembered(roots, since, &self.conversations, &mut self.names)
    }

    /// The records of the transcripts below `folder` written to since `since`,
    /// and of those that are gone, since `kept`. Blocks.
    ///
    /// `roots` are the folders one account keeps transcripts in; it has none
    /// only when all are missing.
    pub(crate) fn folder(
        &mut self,
        provider: Provider,
        roots: &[PathBuf],
        since: i64,
        kept: i64,
    ) -> Folder {
        if provider == Provider::OpenCode
            && let Some(root) = roots.first()
        {
            return opencode::read(root, since, &mut self.databases, &mut self.names);
        }
        let exists = |root: &&PathBuf| root.try_exists().unwrap_or(true);
        let mut found = Folder {
            missing: !roots.iter().any(|root| exists(&root)),
            primary_missing: roots.first().is_some_and(|root| !exists(&root)),
            ..Folder::default()
        };
        let mut there = HashSet::new();
        let mut walked = Vec::new();
        for root in roots.iter().filter(exists) {
            let walk = Walk::of(root, provider.file_name());
            found.unread += walk.failed;
            walked.extend(walk.files);
        }
        for path in walked {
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
            let key = (provider, path);
            let known = self
                .files
                .get(&key)
                .filter(|saved| saved.size == size && saved.modified == modified);
            if let Some(saved) = known {
                found.files.push(Arc::clone(&saved.read));
                continue;
            }
            match read(&key.1, provider, &mut self.names) {
                Ok(transcript) => {
                    let transcript = Arc::new(transcript);
                    found.files.push(Arc::clone(&transcript));
                    let saved = Saved {
                        size,
                        modified,
                        read: transcript,
                    };
                    self.files.insert(key, saved);
                    self.changed = true;
                }
                Err(_) => found.unread += 1,
            }
        }
        for root in roots {
            found
                .files
                .extend(self.gone(provider, root, since.max(kept), &there));
        }
        found
    }

    /// What was read before of the transcripts below `roots`, without looking
    /// for what has changed.
    pub(crate) fn remembered(&self, provider: Provider, roots: &[PathBuf], since: i64) -> Folder {
        let exists = |root: &PathBuf| root.try_exists().unwrap_or(true);
        let none = HashSet::new();
        let files = roots
            .iter()
            .flat_map(|root| self.gone(provider, root, since, &none));
        Folder {
            missing: !roots.iter().any(exists),
            files: files.collect(),
            ..Folder::default()
        }
    }

    /// Whether anything that still counts is held of transcripts below `roots`.
    pub(crate) fn holds(&self, provider: Provider, roots: &[PathBuf], since: i64) -> bool {
        self.files.iter().any(|((of, path), saved)| {
            *of == provider
                && saved.modified >= since
                && !(saved.read.records.is_empty() && saved.read.malformed.is_empty())
                && roots.iter().any(|root| path.starts_with(root))
        })
    }

    /// Forgets the transcripts written to last before `cutoff`: the user
    /// keeps no history from before it.
    pub(crate) fn forget(&mut self, cutoff: i64) {
        let before = self.files.len();
        self.files.retain(|_, saved| saved.modified >= cutoff);
        if self.files.len() == before {
            return;
        }
        self.changed = true;
        for since in self.covered.values_mut() {
            *since = (*since).max(cutoff);
        }
    }

    /// Transcripts that were there before: Claude deletes old ones, and what
    /// they used was used.
    fn gone(
        &self,
        provider: Provider,
        folder: &Path,
        since: i64,
        there: &HashSet<PathBuf>,
    ) -> Vec<Arc<Transcript>> {
        let mut gone: Vec<_> = self
            .files
            .iter()
            .filter(|((of, path), saved)| {
                *of == provider
                    && saved.modified >= since
                    && path.starts_with(folder)
                    && !there.contains(path)
            })
            .collect();
        gone.sort_unstable_by_key(|((_, path), _)| path);
        gone.into_iter()
            .map(|(_, saved)| Arc::clone(&saved.read))
            .collect()
    }
}
