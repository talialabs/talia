//! What was read is kept over a restart (`usage/usageScanCache.ts`), so that
//! what a deleted transcript used stays in the totals. The files are laid out
//! as upstream's, without the places a reader stopped at: a changed transcript
//! is read whole here. The files of upstream's older versions are read too, as
//! upstream reads them, and go once this version's is saved.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use indexmap::IndexMap;
use serde::ser::{SerializeSeq as _, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::records::{Names, Provider, Record, SYNTHETIC, Speed, Totals};
use crate::scan::{Library, Saved, Transcript};

pub(crate) const TRANSCRIPTS: &str = "usage-scan-cache-v21.json";
const CONVERSATIONS: &str = "usage-antigravity-cache-v1.json";
const DATABASES: &str = "usage-opencode-cache-v1.json";
const VERSION: u64 = 21;
/// The oldest version whose records upstream still takes.
const OLDEST: u64 = 4;
/// The one older file that upstream reads beside this version's: it saved
/// what changed into a second file, and a server of that version may still
/// write here.
const BESIDE: &str = "usage-scan-cache-v20.json";
const SPEEDS: [Speed; 3] = [Speed::Standard, Speed::Fast, Speed::Ultrafast];

/// Where an account's folder really was, and on which volume: it is still
/// that one when the folder is gone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Known {
    pub dir: PathBuf,
    #[serde(rename = "volumeId")]
    pub volume: String,
    /// The real path of each folder read for it.
    #[serde(rename = "transcriptDirs", default)]
    pub roots: BTreeMap<PathBuf, PathBuf>,
}

#[derive(Default)]
struct Interned {
    list: Vec<Arc<str>>,
    at: HashMap<Arc<str>, usize>,
}

impl Interned {
    fn of(&mut self, text: &Arc<str>) -> usize {
        if let Some(at) = self.at.get(text) {
            return *at;
        }
        self.at.insert(Arc::clone(text), self.list.len());
        self.list.push(Arc::clone(text));
        self.list.len() - 1
    }
}

/// One record, as a list of its fields.
struct Row<'a> {
    record: &'a Record,
    model: usize,
    session: usize,
    priced_as: Option<usize>,
}

impl Serialize for Row<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let record = self.record;
        let totals = &record.totals;
        let mut row = serializer.serialize_seq(None)?;
        row.serialize_element(&record.at)?;
        row.serialize_element(&self.model)?;
        row.serialize_element(&self.session)?;
        for count in [
            totals.input,
            totals.cached,
            totals.created,
            totals.output,
            totals.reasoning,
        ] {
            row.serialize_element(&count)?;
        }
        row.serialize_element(&record.key)?;
        row.serialize_element(&record.cost)?;
        let speed = SPEEDS.iter().position(|speed| *speed == record.speed);
        row.serialize_element(&speed)?;
        row.serialize_element(&self.priced_as)?;
        let many = record.calls > 1;
        if many || totals.created_1h > 0 {
            row.serialize_element(&record.unresolved.as_deref())?;
            row.serialize_element(&totals.created_1h)?;
        } else if let Some(turn) = record.unresolved.as_deref() {
            row.serialize_element(turn)?;
        }
        if many {
            row.serialize_element(&record.calls)?;
        }
        row.end()
    }
}

#[derive(Serialize)]
struct File<'a> {
    /// -1 for an entry that stands until its transcript is read again.
    s: i64,
    m: i64,
    p: &'static str,
    r: Vec<Row<'a>>,
    t: [(); 0],
    mr: usize,
    #[serde(skip_serializing_if = "<[i64]>::is_empty")]
    mt: &'a [i64],
    o: u64,
    gl: u64,
    gh: u64,
    cs: (),
}

#[derive(Serialize)]
struct Document<'a> {
    files: IndexMap<&'a str, File<'a>>,
    sources: IndexMap<String, &'a Known>,
    #[serde(rename = "coveredSince")]
    covered: &'a BTreeMap<String, i64>,
    version: u64,
    #[serde(rename = "grokTurnFallback")]
    grok_turn_fallback: bool,
    #[serde(rename = "piCacheWrite1h")]
    pi_cache_write_1h: bool,
    models: Vec<Arc<str>>,
    sessions: Vec<Arc<str>>,
}

fn transcripts(library: &Library) -> serde_json::Result<String> {
    let (mut models, mut sessions) = (Interned::default(), Interned::default());
    let mut held: Vec<_> = library.files.iter().collect();
    held.sort_unstable_by_key(|((provider, path), _)| (path, provider.rank()));
    let mut files = IndexMap::new();
    for ((provider, path), saved) in held {
        let Some(path) = path.to_str() else {
            continue;
        };
        let rows = saved.read.records.iter().map(|record| Row {
            record,
            model: models.of(&record.model),
            session: sessions.of(&record.session),
            priced_as: record.priced_as.as_ref().map(|name| models.of(name)),
        });
        let file = File {
            s: i64::try_from(saved.size).unwrap_or(-1),
            m: saved.modified,
            p: provider.name(),
            r: rows.collect(),
            t: [],
            mr: saved.read.malformed.len(),
            mt: &saved.read.malformed,
            o: 0,
            gl: 0,
            gh: 0,
            cs: (),
        };
        files.insert(path, file);
    }
    let sources = library
        .sources
        .iter()
        .filter_map(|((provider, dir), known)| {
            Some((format!("{}\0{}", provider.name(), dir.to_str()?), known))
        });
    talia_json::to_string(&Document {
        files,
        sources: sources.collect(),
        covered: &library.covered,
        version: VERSION,
        grok_turn_fallback: true,
        pi_cache_write_1h: true,
        models: models.list,
        sessions: sessions.list,
    })
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "cut off as Math.trunc does; a negative count is none"
)]
fn whole(value: &Value) -> Option<u64> {
    let number = || number(value).map(|number| number.max(0.0) as u64);
    value.as_u64().or_else(number)
}

#[allow(clippy::cast_possible_truncation, reason = "milliseconds fit")]
fn instant(value: &Value) -> Option<i64> {
    let number = || number(value).map(|number| number as i64);
    value.as_i64().or_else(number)
}

fn row(
    row: &Value,
    provider: Provider,
    models: &[Arc<str>],
    sessions: &[Arc<str>],
) -> Option<Record> {
    let row = row.as_array().filter(|row| row.len() >= 11)?;
    let at_index = |value: &Value| usize::try_from(value.as_u64()?).ok();
    let optional = |at: usize| row.get(at).filter(|value| !value.is_null());
    let priced_as = match optional(11) {
        Some(index) => Some(Arc::clone(models.get(at_index(index)?)?)),
        None => None,
    };
    let session = at_index(&row[2]).and_then(|at| sessions.get(at));
    Some(Record {
        provider,
        at: instant(&row[0])?,
        model: Arc::clone(models.get(at_index(&row[1])?)?),
        priced_as,
        session: session.cloned().unwrap_or_else(|| "".into()),
        totals: Totals {
            input: whole(&row[3])?,
            cached: whole(&row[4])?,
            created: whole(&row[5])?,
            output: whole(&row[6])?,
            reasoning: whole(&row[7])?,
            created_1h: row.get(13).map_or(Some(0), whole)?,
        },
        key: row[8].as_str().map(Into::into),
        unresolved: optional(12).and_then(Value::as_str).map(Into::into),
        cost: row[9].as_f64(),
        speed: *SPEEDS.get(at_index(&row[10])?)?,
        calls: match row.get(14) {
            Some(calls) => whole(calls).filter(|calls| *calls > 1).unwrap_or(0),
            None => 0,
        },
    })
}

/// A saved file. What it holds of each transcript stays text until
/// [`entries`] takes it: parsed all at once, a file needs twelve times its
/// size, and glibc keeps that (`docs/design/as-built/talia-memory.md`).
#[derive(Deserialize)]
struct Read<'a> {
    version: u64,
    /// Upstream names a file, and writes what changed since into another.
    #[serde(default, rename = "baseId")]
    base: Option<String>,
    models: Vec<String>,
    sessions: Vec<String>,
    #[serde(borrow)]
    files: IndexMap<String, &'a RawValue>,
    #[serde(default)]
    sources: IndexMap<String, Value>,
    #[serde(default, rename = "coveredSince")]
    covered: BTreeMap<String, Value>,
    #[serde(default, rename = "grokTurnFallback")]
    grok_turn_fallback: Value,
    #[serde(default, rename = "piCacheWrite1h")]
    pi_cache_write_1h: Value,
}

impl Read<'_> {
    /// Whether an older reader of `provider` got something wrong, so that a
    /// transcript that is still there is read again. One that was deleted stays
    /// counted as it was.
    fn outdated(&self, provider: Provider, malformed: u64) -> bool {
        let version = self.version;
        match provider {
            Provider::Claude => version < 19,
            Provider::Grok => version < 21 || self.grok_turn_fallback != true,
            Provider::Pi => self.pi_cache_write_1h != true || version < 6,
            Provider::Codex => version < 14 || (version < 15 && malformed > 0),
            _ => false,
        }
    }

    /// The entry of one transcript. `None` when it is damaged: a part of it
    /// would pass for all.
    fn entry(
        &self,
        value: &Value,
        models: &[Arc<str>],
        sessions: &[Arc<str>],
    ) -> Option<(Provider, Saved)> {
        let provider = Provider::of_transcripts(value["p"].as_str()?)?;
        let lists = [value["r"].as_array()?, value["t"].as_array()?];
        // They are kept, so without room to spare.
        let mut records = Vec::with_capacity(lists.iter().map(|list| list.len()).sum());
        for list in lists {
            for held in list {
                let mut record = row(held, provider, models, sessions)?;
                // Saved by versions that did not yet leave it out.
                if provider == Provider::Claude && &*record.model == SYNTHETIC {
                    continue;
                }
                if self.version < 7 {
                    record.unresolved = None;
                }
                if provider == Provider::Grok && self.version < 17 {
                    keyed_by_time(&mut record);
                }
                records.push(record);
            }
        }
        let malformed = value["mr"].as_u64().unwrap_or(0);
        let dates = value["mt"].as_array();
        // A count saved without dates cannot be limited to a window.
        let undated = dates.is_none() && malformed > 0;
        let read = Arc::new(Transcript {
            records,
            malformed: dates.into_iter().flatten().filter_map(instant).collect(),
        });
        let size = if undated || self.outdated(provider, malformed) {
            UNREAD
        } else {
            // Upstream writes -1 for one that it has yet to read again.
            value["s"].as_u64().or_else(|| {
                number(&value["s"]).map(|size| if size < 0.0 { UNREAD } else { size as u64 })
            })?
        };
        let saved = Saved {
            size,
            modified: instant(&value["m"])?,
            read,
            position: None,
        };
        Some((provider, saved))
    }
}

/// The size of an entry whose transcript, if it is still there, is read again:
/// no file has it.
const UNREAD: u64 = u64::MAX;

/// Older Grok keys did not say when, and have to match those of a transcript
/// that moved and was read again.
fn keyed_by_time(record: &mut Record) {
    let Some(key) = &record.key else { return };
    let (model, at) = (format!(":{}", record.model), record.at);
    if let Some(rest) = key.strip_suffix(&model)
        && !key.ends_with(&format!(":{at}{model}"))
    {
        record.key = Some(format!("{rest}:{at}{model}").into());
    }
}

fn parsed(text: &[u8]) -> Option<Read<'_>> {
    let read = serde_json::from_slice::<Read<'_>>(text).ok()?;
    (read.version == VERSION).then_some(read)
}

type Entries = Vec<((Provider, PathBuf), Saved)>;

/// The transcripts of a saved file, and false when a damaged one was left out.
fn entries(read: &Read<'_>, names: &mut Names) -> (Entries, bool) {
    let mut known =
        |list: &[String]| -> Vec<Arc<str>> { list.iter().map(|name| names.of(name)).collect() };
    let models = known(&read.models);
    let sessions = known(&read.sessions);
    let mut taken = Vec::with_capacity(read.files.len());
    for (path, text) in &read.files {
        let value = serde_json::from_str::<Value>(text.get()).ok();
        let entry = value.and_then(|value| read.entry(&value, &models, &sessions));
        if let Some((provider, saved)) = entry {
            taken.push(((provider, PathBuf::from(path)), saved));
        }
    }
    let whole = taken.len() == read.files.len();
    (taken, whole)
}

fn take_sources(sources: IndexMap<String, Value>, library: &mut Library) {
    for (key, value) in sources {
        let held = key.split_once('\0').and_then(|(provider, dir)| {
            let known = serde_json::from_value(value).ok()?;
            Some(((Provider::of_transcripts(provider)?, dir.into()), known))
        });
        if let Some((asked, known)) = held {
            library.sources.insert(asked, known);
        }
    }
}

/// Takes what a saved file of this version holds. False when a damaged entry
/// was left out.
fn take(read: Read<'_>, library: &mut Library) -> bool {
    let (files, whole) = entries(&read, &mut library.names);
    library.files.extend(files);
    take_sources(read.sources, library);
    let covered = read.covered.iter();
    library
        .covered
        .extend(covered.filter_map(|(key, since)| Some((key.clone(), instant(since)?))));
    whole
}

/// What a file of an older version holds, or `None` when it is not JSON. One
/// of a version that is not understood holds nothing.
fn older(text: &[u8]) -> Option<Option<Read<'_>>> {
    match serde_json::from_slice::<Read<'_>>(text) {
        Ok(read) => Some(Some(read).filter(|read| (OLDEST..=VERSION).contains(&read.version))),
        Err(_) => serde_json::from_slice::<Value>(text).ok().map(|_| None),
    }
}

/// Takes what the file `name` of an older version holds, with what was saved
/// since into its second file, and nothing that is there already. `false` when
/// there is no such file. Coverage is not taken: it holds of this version's
/// files only.
fn take_older(state_dir: &Path, name: &str, library: &mut Library, current: bool) -> bool {
    let Ok(text) = std::fs::read(state_dir.join(name)) else {
        return false;
    };
    let Some(read) = older(&text) else {
        return false;
    };
    library.changed = true;
    let Some(mut read) = read else {
        return true;
    };
    let mut snapshot = HashMap::new();
    let (files, _) = entries(&read, &mut library.names);
    for (key, saved) in files {
        snapshot.insert(key.clone(), saved.modified);
        library.files.entry(key).or_insert(saved);
    }
    let changes = state_dir.join(format!("{name}.changes"));
    let text = std::fs::read(&changes).unwrap_or_default();
    let changes = match older(&text) {
        Some(changes) => changes,
        // It may hold usage that the file lacks: kept for a later start.
        None if changes.exists() => {
            library.unmerged = Some(name.to_owned());
            None
        }
        None => None,
    };
    let changes = changes.filter(|changes| read.base.is_some() && changes.base == read.base);
    if let Some(changes) = changes {
        for (key, saved) in entries(&changes, &mut library.names).0 {
            // One that was read since the snapshot is newer than the change.
            let loaded = library.files.get(&key);
            if loaded.is_none_or(|loaded| snapshot.get(&key) == Some(&loaded.modified)) {
                library.files.insert(key, saved);
            }
        }
        read.sources = changes.sources;
    }
    if !current {
        take_sources(read.sources, library);
    }
    true
}

/// The names of upstream's older files, the newest first.
fn older_names() -> impl Iterator<Item = String> {
    let numbered = (5..VERSION)
        .rev()
        .map(|version| format!("usage-scan-cache-v{version}.json"));
    numbered.chain(["usage-scan-cache.json".to_owned()])
}

/// Removes the older files, once this version's holds what they held.
fn remove_older(state_dir: &Path, unmerged: Option<&str>) {
    for name in older_names().filter(|name| unmerged != Some(name)) {
        for name in [format!("{name}.changes"), name] {
            if let Err(error) = std::fs::remove_file(state_dir.join(name))
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(%error, "an older saved usage file is not removed");
            }
        }
    }
}

/// A saved file that cannot be read whole is kept under another name, as the
/// next save writes over it. One of which nothing was taken is moved there.
fn set_aside(file: &Path, taken: bool) {
    let mut name = file.as_os_str().to_owned();
    name.push(".unreadable");
    let done = match taken {
        true => std::fs::copy(file, &name).map(drop),
        false => std::fs::rename(file, &name),
    };
    match done {
        Ok(()) => tracing::warn!(file = ?name, "a saved usage file is damaged, and kept"),
        Err(error) => tracing::warn!(%error, file = ?name, "a damaged saved file is not kept"),
    }
}

/// `None` when there is no file, `Some(None)` when it cannot be read.
fn saved(file: &Path) -> Option<Option<Vec<u8>>> {
    match std::fs::read(file) {
        Ok(text) => Some(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(None),
    }
}

/// Takes a saved file of transcripts with `take_it`, and sets it aside when
/// not all of it could be. `false` then.
fn load_file(file: &Path, take_it: impl FnOnce(&[u8]) -> Option<bool>) -> bool {
    let Some(text) = saved(file) else {
        return true;
    };
    let taken = text.and_then(|text| take_it(&text));
    if taken != Some(true) {
        set_aside(file, taken.is_some());
    }
    taken == Some(true)
}

/// Reads what an earlier run saved. Blocks.
pub(crate) fn load(state_dir: &Path, library: &mut Library) {
    let mut base = None;
    let mut current = false;
    let mut whole = load_file(&state_dir.join(TRANSCRIPTS), |text| {
        let read = parsed(text)?;
        base.clone_from(&read.base);
        current = true;
        Some(take(read, library))
    });
    // What upstream saved since: talia writes all of it at once.
    if let Some(base) = base {
        let changes = state_dir.join(format!("{TRANSCRIPTS}.changes"));
        whole &= load_file(&changes, |text| {
            let read = parsed(text)?;
            // Of another full write: stale, not damaged.
            Some(read.base.as_ref() != Some(&base) || take(read, library))
        });
    }
    if current {
        take_older(state_dir, BESIDE, library, true);
    } else {
        older_names().any(|name| take_older(state_dir, &name, library, false));
    }
    // Which windows were read holds only with all that was read of them.
    if !whole || library.files.is_empty() {
        library.covered.clear();
    }
    load_file(&state_dir.join(CONVERSATIONS), |text| {
        library.conversations.decode(text, &mut library.names)
    });
    load_file(&state_dir.join(DATABASES), |text| {
        library.databases.decode(text, &mut library.names)
    });
}

/// Replaces `file` in one step. A new one only its owner may read, and a
/// link stays a link.
pub(crate) fn replace(file: &Path, text: &str) -> io::Result<()> {
    talia_settings::write_atomically(file, text.as_bytes())
}

/// Saves what changed, writing without the library held, so that no reading
/// waits for the disk. `writing` keeps two saves from crossing. What cannot be
/// saved now is tried again with the next. Blocks.
pub(crate) fn save(state_dir: &Path, writing: &Mutex<()>, library: &Mutex<Library>) {
    let lock = || library.lock().unwrap_or_else(PoisonError::into_inner);
    let _one = writing.lock().unwrap_or_else(PoisonError::into_inner);
    let (read, unmerged, conversations, databases) = {
        let mut library = lock();
        let read = std::mem::take(&mut library.changed).then(|| transcripts(&library));
        let unmerged = library.unmerged.clone();
        let changed = std::mem::take(&mut library.conversations.changed);
        let conversations = changed.then(|| library.conversations.encode());
        let changed = std::mem::take(&mut library.databases.changed);
        let databases = changed.then(|| library.databases.encode());
        (read, unmerged, conversations, databases)
    };
    let write = |name: &str, text: serde_json::Result<String>| {
        let text = text.map_err(io::Error::other)?;
        replace(&state_dir.join(name), &text)
    };
    if let Some(text) = read {
        match write(TRANSCRIPTS, text) {
            Ok(()) => {
                // What upstream had saved since its last full write: left
                // there, it would keep on disk what is forgotten here.
                let changes = state_dir.join(format!("{TRANSCRIPTS}.changes"));
                if let Err(error) = std::fs::remove_file(changes)
                    && error.kind() != io::ErrorKind::NotFound
                {
                    tracing::warn!(%error, "upstream's saved changes are not removed");
                }
                remove_older(state_dir, unmerged.as_deref());
            }
            Err(error) => {
                tracing::warn!(%error, "the read transcripts are not saved");
                lock().changed = true;
            }
        }
    }
    if let Some(text) = conversations
        && let Err(error) = write(CONVERSATIONS, text)
    {
        tracing::warn!(%error, "the read conversations are not saved");
        lock().conversations.changed = true;
    }
    if let Some(text) = databases
        && let Err(error) = write(DATABASES, text)
    {
        tracing::warn!(%error, "the read databases are not saved");
        lock().databases.changed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: &str = r#"{"version":21,"models":["m"],"sessions":["s"],
        "coveredSince":{"claude /p":1},"files":{
        "/p/good.jsonl":{"s":1,"m":1,"p":"claude","r":[],"t":[]},
        "/p/bad.jsonl":{"s":1,"m":1,"p":"claude","r":[[1]],"t":[]}}}"#;

    #[test]
    fn a_damaged_file_is_set_aside_before_it_is_written_over() {
        for (text, files, moved) in [("not a cache", 0, true), (ROW, 1, false)] {
            let folder = tempfile::tempdir().expect("a folder");
            let file = folder.path().join(TRANSCRIPTS);
            std::fs::write(&file, text).expect("written");
            let mut library = Library::default();
            load(folder.path(), &mut library);
            assert_eq!(library.files.len(), files);
            assert!(library.covered.is_empty());
            let aside = folder.path().join(format!("{TRANSCRIPTS}.unreadable"));
            assert_eq!(std::fs::read_to_string(aside).ok().as_deref(), Some(text));
            assert_eq!(file.exists(), !moved);
        }
    }

    /// Each is read by itself, so what is wrong within one says nothing of the
    /// others.
    #[test]
    fn an_entry_that_cannot_be_parsed_costs_the_others_nothing() {
        let row = r#"[1,0,0,2,3,4,5,0,"key",null,0]"#;
        let good = format!(r#"{{"s":1,"m":1,"p":"claude","r":[{row}],"t":[{row}]}}"#);
        let bad = good.replace("[1,0,0,", "[1e999,0,0,");
        let folder = tempfile::tempdir().expect("a folder");
        let text = format!(
            r#"{{"files":{{"/a":{good},"/b":{bad},"/c":{good}}},"version":21,"models":["m"],"sessions":["s"]}}"#
        );
        std::fs::write(folder.path().join(TRANSCRIPTS), &text).expect("written");
        let mut library = Library::default();
        load(folder.path(), &mut library);
        let mut held: Vec<_> = library.files.iter().collect();
        held.sort_unstable_by_key(|((_, path), _)| path);
        let held = held
            .iter()
            .map(|((_, path), saved)| (path.to_str(), saved.read.records.len()));
        assert_eq!(held.collect::<Vec<_>>(), [(Some("/a"), 2), (Some("/c"), 2)]);
        let aside = folder.path().join(format!("{TRANSCRIPTS}.unreadable"));
        assert_eq!(std::fs::read_to_string(aside).ok(), Some(text));
    }

    #[test]
    fn a_save_that_fails_is_tried_again_and_the_files_are_the_owners() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().expect("a folder");
        let file = folder.path().join(TRANSCRIPTS);
        let changes = folder.path().join(format!("{TRANSCRIPTS}.changes"));
        std::fs::write(&changes, "from upstream").expect("written");
        // A folder where the file belongs: the file cannot be put there.
        std::fs::create_dir(&file).expect("made");
        let (writing, library) = (Mutex::new(()), Mutex::new(Library::default()));
        library.lock().expect("held").changed = true;
        save(folder.path(), &writing, &library);
        assert!(library.lock().expect("held").changed);
        assert!(changes.exists());

        std::fs::remove_dir(&file).expect("removed");
        save(folder.path(), &writing, &library);
        assert!(!library.lock().expect("held").changed);
        assert!(!changes.exists());
        let mode = std::fs::metadata(&file)
            .expect("saved")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
