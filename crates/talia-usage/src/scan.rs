//! Reading the transcripts (`usage/usageTranscriptReader.ts`). A file is read
//! again only when it has changed.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use crate::antigravity;
use crate::opencode;
use crate::records::{Format, Names, Provider, Record, Speed};
use crate::speeds::Turn;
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
    pub databases: opencode::Databases,
    pub conversations: antigravity::Databases,
    pub names: Names,
    /// Whether the earlier runs' files were read.
    pub loaded: bool,
    /// Whether there is something to save.
    pub changed: bool,
    /// An older version's file whose second file could not be read, and which
    /// stays on disk for a later start.
    pub unmerged: Option<String>,
    /// Counts the changes: an answer made before the last one is not given
    /// again. Read without the library held.
    pub generation: Arc<AtomicU64>,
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

/// The name a compressed transcript had before it was compressed.
fn original(path: &Path) -> Option<PathBuf> {
    let text = path.as_os_str().as_encoded_bytes();
    text.ends_with(b".jsonl.zst")
        .then(|| path.with_extension(""))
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

/// Keeps the speeds looked up for what a changed transcript still holds: the
/// history that told them may be gone by now. Equal requests in order.
fn keep_speeds(before: &Transcript, read: &mut Transcript) {
    if read
        .records
        .iter()
        .all(|record| record.unresolved.is_none())
    {
        return;
    }
    let same = |record: &Record| {
        let totals = &record.totals;
        format!(
            "{}\0{}\0{}\0{}:{}:{}:{}:{}\0{}",
            record.at,
            record.model,
            record.session,
            totals.input,
            totals.cached,
            totals.created,
            totals.output,
            totals.reasoning,
            record.key.as_deref().unwrap_or_default(),
        )
    };
    let mut told: HashMap<String, VecDeque<Option<Speed>>> = HashMap::new();
    for record in &before.records {
        let speed = record.unresolved.is_none().then_some(record.speed);
        told.entry(same(record)).or_default().push_back(speed);
    }
    for record in &mut read.records {
        let speed = told.get_mut(&same(record)).and_then(VecDeque::pop_front);
        if let (Some(_), Some(Some(speed))) = (&record.unresolved, speed) {
            record.speed = speed;
            record.unresolved = None;
        }
    }
}

impl Library {
    /// What was read is not what it was.
    pub(crate) fn touch(&mut self) {
        self.changed = true;
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Gives Codex's requests the speeds their turns were found to have, and
    /// says which transcripts took the place of which.
    pub(crate) fn resolve(
        &mut self,
        speeds: &HashMap<Turn, Speed>,
    ) -> Vec<(Arc<Transcript>, Arc<Transcript>)> {
        let mut replaced = Vec::new();
        let told = |record: &Record| Turn::of(record).and_then(|turn| speeds.get(&turn).copied());
        let files = self.files.iter_mut();
        for (_, saved) in files.filter(|((provider, _), _)| *provider == Provider::Codex) {
            if !saved
                .read
                .records
                .iter()
                .any(|record| told(record).is_some())
            {
                continue;
            }
            let mut records = saved.read.records.clone();
            for record in &mut records {
                if let Some(speed) = told(record) {
                    record.speed = speed;
                    record.unresolved = None;
                }
            }
            let read = Arc::new(Transcript {
                records,
                malformed: saved.read.malformed.clone(),
            });
            replaced.push((std::mem::replace(&mut saved.read, Arc::clone(&read)), read));
        }
        if !replaced.is_empty() {
            self.touch();
        }
        replaced
    }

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
        // The transcripts read from an archive, by the name they had before.
        let mut archived = Vec::new();
        for root in roots.iter().filter(exists) {
            let walk = Walk::of(root, provider.file_name());
            found.unread += walk.failed;
            walked.extend(walk.files);
        }
        let listed: HashSet<PathBuf> = walked.iter().cloned().collect();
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
                archived.extend(original(&key.1));
                continue;
            }
            match read(&key.1, provider, &mut self.names) {
                Ok(mut transcript) => {
                    if let Some(saved) = self.files.get(&key) {
                        keep_speeds(&saved.read, &mut transcript);
                    }
                    let transcript = Arc::new(transcript);
                    found.files.push(Arc::clone(&transcript));
                    let saved = Saved {
                        size,
                        modified,
                        read: transcript,
                    };
                    archived.extend(original(&key.1));
                    self.files.insert(key, saved);
                    self.touch();
                }
                // What was read of it before was used all the same.
                Err(_) => {
                    found.unread += 1;
                    let saved = self.files.get(&key);
                    found
                        .files
                        .extend(saved.map(|saved| Arc::clone(&saved.read)));
                }
            }
        }
        // An archive that was read replaces what was saved of the original,
        // which would else count a second time as a deleted transcript.
        for path in archived {
            if !listed.contains(&path) && self.files.remove(&(provider, path)).is_some() {
                self.touch();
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
        self.touch();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A line without the ids that would have copies counted once.
    const LINE: &str = concat!(
        r#"{"type":"assistant","timestamp":"2026-12-10T09:00:01.000Z","#,
        r#""message":{"model":"a-model","usage":{"input_tokens":1,"output_tokens":1}}}"#,
        "\n",
    );

    fn records(folder: &Folder) -> usize {
        folder.files.iter().map(|file| file.records.len()).sum()
    }

    fn scan(library: &mut Library, root: &Path) -> Folder {
        library.folder(Provider::Claude, &[root.to_owned()], 0, 0)
    }

    #[test]
    fn a_compressed_transcript_replaces_what_was_saved_of_the_original() {
        let root = tempfile::tempdir().expect("a folder");
        let plain = root.path().join("a.jsonl");
        fs::write(&plain, LINE).expect("written");
        let mut library = Library::default();
        assert_eq!(records(&scan(&mut library, root.path())), 1);
        let packed = zstd::encode_all(LINE.as_bytes(), 0).expect("compressed");
        fs::write(root.path().join("a.jsonl.zst"), packed).expect("written");
        fs::remove_file(&plain).expect("removed");
        assert_eq!(records(&scan(&mut library, root.path())), 1);
        assert_eq!(records(&scan(&mut library, root.path())), 1);
    }

    #[test]
    fn a_transcript_that_can_no_longer_be_read_counts_as_it_was_read() {
        let root = tempfile::tempdir().expect("a folder");
        let file = root.path().join("a.jsonl.zst");
        let packed = zstd::encode_all(LINE.as_bytes(), 0).expect("compressed");
        fs::write(&file, packed).expect("written");
        let mut library = Library::default();
        assert_eq!(records(&scan(&mut library, root.path())), 1);
        fs::write(&file, "no longer an archive").expect("written");
        let folder = scan(&mut library, root.path());
        assert_eq!((records(&folder), folder.unread), (1, 1));
    }
}
