//! What OpenCode used (`provider-opencode/src/server/usage.ts`): the messages
//! in its databases, and those of older versions, one JSON file each.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_claude::launch;
use talia_prims::collate::locale_compare;
use talia_prims::js;

use crate::records::{Names, Provider, Record, Speed, Totals};
use crate::scan::{Folder, Transcript};

const UNREAD: &str = "Some OpenCode history could not be read.";

/// The folders of OpenCode's data: those named by `OPENCODE_DATA_DIR`, else the
/// one below `XDG_DATA_HOME`.
pub(crate) fn folders(env: &BTreeMap<OsString, OsString>, home: &Path) -> Vec<PathBuf> {
    let var = |name: &str| env.get(OsStr::new(name)).and_then(|value| value.to_str());
    let named: Vec<&str> = var("OPENCODE_DATA_DIR")
        .into_iter()
        .flat_map(|value| value.split(','))
        .map(js::trim)
        .filter(|value| !value.is_empty())
        .collect();
    let roots = if named.is_empty() {
        let data = var("XDG_DATA_HOME").map(js::trim).map(PathBuf::from);
        let data = data
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        vec![data.join("opencode")]
    } else {
        named
            .into_iter()
            .map(|root| launch::resolve(None, &launch::expand_home(root, home)))
            .collect()
    };
    roots
        .into_iter()
        .map(|root| fs::canonicalize(&root).unwrap_or(root))
        .collect()
}

/// A database as it was last read.
struct Snapshot {
    stamp: String,
    since: i64,
    missing_tables: bool,
    records: Vec<Record>,
}

/// The databases as they were last read, also by earlier runs.
#[derive(Default)]
pub(crate) struct Databases {
    held: HashMap<PathBuf, Snapshot>,
    /// Whether there is something to save.
    pub changed: bool,
}

/// `OPENCODE_CACHE_VERSION`
const CACHE_VERSION: u64 = 4;

/// A record of the saved file: time, model, the name it is priced by, session,
/// the five counts, what OpenCode says it cost, and its key.
type Row<S> = (
    i64,
    usize,
    Option<usize>,
    usize,
    u64,
    u64,
    u64,
    u64,
    u64,
    Option<f64>,
    Option<S>,
);

#[derive(Serialize, Deserialize)]
struct Entry<S> {
    #[serde(rename = "s")]
    stamp: String,
    #[serde(rename = "c")]
    since: i64,
    #[serde(rename = "mt", default, skip_serializing_if = "std::ops::Not::not")]
    missing_tables: bool,
    #[serde(rename = "r")]
    rows: Vec<Row<S>>,
}

#[derive(Serialize)]
struct Document<'a> {
    version: u64,
    strings: IndexSet<&'a str>,
    databases: IndexMap<String, Entry<&'a str>>,
}

#[derive(Deserialize)]
struct Saved {
    version: u64,
    strings: Vec<String>,
    databases: IndexMap<String, Value>,
}

impl Databases {
    /// The saved file, laid out as upstream's.
    pub(crate) fn encode(&self) -> serde_json::Result<String> {
        let mut strings = IndexSet::new();
        let mut databases = IndexMap::new();
        let mut held: Vec<_> = self.held.iter().collect();
        held.sort_unstable_by_key(|(path, _)| *path);
        for (path, snapshot) in held {
            let rows = snapshot.records.iter().map(|record| {
                let mut index = |text| strings.insert_full(text).0;
                let totals = &record.totals;
                (
                    record.at,
                    index(&*record.model),
                    record.priced_as.as_deref().map(&mut index),
                    index(&*record.session),
                    totals.input,
                    totals.cached,
                    totals.created,
                    totals.output,
                    totals.reasoning,
                    record.cost,
                    record.key.as_deref(),
                )
            });
            let entry = Entry {
                stamp: snapshot.stamp.clone(),
                since: snapshot.since,
                missing_tables: snapshot.missing_tables,
                rows: rows.collect(),
            };
            databases.insert(path.to_string_lossy().into_owned(), entry);
        }
        serde_json::to_string(&Document {
            version: CACHE_VERSION,
            strings,
            databases,
        })
    }

    /// Takes what an earlier run saved; a damaged entry is left out whole.
    /// `None` when `text` is no such file, and whether all of it was taken.
    pub(crate) fn decode(&mut self, text: &[u8], names: &mut Names) -> Option<bool> {
        let saved = serde_json::from_slice::<Saved>(text).ok()?;
        if saved.version != CACHE_VERSION {
            return None;
        }
        let strings: Vec<_> = saved.strings.iter().map(|text| names.of(text)).collect();
        let mut whole = true;
        for (path, value) in saved.databases {
            let entry = serde_json::from_value::<Entry<Box<str>>>(value).ok();
            let snapshot = entry.and_then(|entry| {
                let at = |index: usize| strings.get(index).map(Arc::clone);
                let records = entry.rows.into_iter().map(|row| {
                    let (time, model, priced_as, session, input, cached) =
                        (row.0, row.1, row.2, row.3, row.4, row.5);
                    Some(Record {
                        provider: Provider::OpenCode,
                        at: time,
                        model: at(model)?,
                        priced_as: match priced_as {
                            Some(index) => Some(at(index)?),
                            None => None,
                        },
                        session: at(session)?,
                        totals: Totals {
                            input,
                            cached,
                            created: row.6,
                            created_1h: 0,
                            output: row.7,
                            reasoning: row.8,
                        },
                        cost: row.9,
                        speed: Speed::Standard,
                        calls: 0,
                        key: row.10,
                        unresolved: None,
                    })
                });
                Some(Snapshot {
                    records: records.collect::<Option<_>>()?,
                    stamp: entry.stamp,
                    since: entry.since,
                    missing_tables: entry.missing_tables,
                })
            });
            match snapshot {
                Some(snapshot) => {
                    self.held.insert(path.into(), snapshot);
                }
                None => whole = false,
            }
        }
        Some(whole)
    }

    /// What the databases below `root` held when they were last read, without
    /// looking at them. `None` when that does not answer for `since`.
    pub(crate) fn remembered(&self, root: &Path, since: i64) -> Option<Folder> {
        let mut held: Vec<(&str, &Snapshot)> = self
            .held
            .iter()
            .filter(|(path, _)| path.parent() == Some(root))
            .filter_map(|(path, snapshot)| Some((path.file_name()?.to_str()?, snapshot)))
            .filter(|(name, _)| is_database(name))
            .collect();
        if held.iter().any(|(_, snapshot)| snapshot.since > since) {
            return None;
        }
        held.sort_by(|(a, _), (b, _)| in_order(a, b));
        let mut found = Found::default();
        for (_, snapshot) in held {
            let mut records = Vec::new();
            for record in &snapshot.records {
                take(&mut records, &mut found.seen, record, since);
            }
            found.failed |= snapshot.missing_tables;
            found.add(records);
        }
        found
            .files
            .iter()
            .any(|file| !file.records.is_empty())
            .then(|| Folder {
                files: found.files,
                note: found.failed.then_some(UNREAD),
                ..Folder::default()
            })
    }
}

/// `opencode.db` first: its copy of a message is the one that counts.
fn in_order(a: &str, b: &str) -> Ordering {
    (a != "opencode.db")
        .cmp(&(b != "opencode.db"))
        .then_with(|| locale_compare(a, b))
}

/// `^opencode(?:-[a-zA-Z0-9_-]+)?\.db$`
fn is_database(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".db") else {
        return false;
    };
    stem == "opencode"
        || stem.strip_prefix("opencode-").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

/// What tells one state of a file from another.
fn stamp(path: &Path) -> String {
    fs::metadata(path).map_or_else(
        |_| "none".to_owned(),
        |m| {
            format!(
                "{}:{}:{}.{}:{}.{}:{}",
                m.dev(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
                m.ino()
            )
        },
    )
}

/// Takes what was not seen yet of what is inside the window.
fn take(records: &mut Vec<Record>, seen: &mut HashSet<Box<str>>, record: &Record, since: i64) {
    if record.at < since {
        return;
    }
    if let Some(key) = &record.key
        && !seen.insert(key.clone())
    {
        return;
    }
    records.push(record.clone());
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a positive number, cut off as Math.trunc does"
)]
fn count(value: &Value) -> u64 {
    value
        .as_f64()
        .filter(|number| *number > 0.0)
        .map_or(0, |number| number as u64)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// `nvidiaRateModel`: LiteLLM lists NVIDIA's names of other makers' models
/// without a price.
fn nvidia_rate(model: &str) -> Option<String> {
    let (maker, rest) = model.split_once('/')?;
    let maker = match maker {
        "minimaxai" => "minimax",
        "moonshotai" => "moonshot",
        "z-ai" => "zai",
        _ => return None,
    };
    Some(format!("{maker}/{rest}"))
}

/// Who a message is of, as its row or its file says.
#[derive(Default)]
struct Given<'a> {
    id: &'a str,
    session: &'a str,
    at: Option<i64>,
}

/// `parseOpenCodeMessage`
#[allow(
    clippy::cast_possible_truncation,
    reason = "times are kept to the millisecond"
)]
fn parse(source: &str, given: &Given<'_>, names: &mut Names) -> Option<Record> {
    let message: Value = serde_json::from_str(source).ok()?;
    let role = &message["role"];
    if !role.is_null() && role != "assistant" {
        return None;
    }
    let tokens = &message["tokens"];
    let reference = &message["model"];
    let first = |values: [&str; 3]| {
        values
            .into_iter()
            .find(|value| !value.is_empty())
            .unwrap_or_default()
            .to_owned()
    };
    let model = first([
        text(&reference["id"]),
        text(&reference["modelID"]),
        text(&message["modelID"]),
    ]);
    let maker = first([
        text(&reference["providerID"]),
        text(&message["providerID"]),
        "",
    ]);
    let at = match &message["time"]["created"] {
        Value::Null => given.at?,
        at => at.as_f64()? as i64,
    };
    if model.is_empty() {
        return None;
    }
    let reasoning = count(&tokens["reasoning"]);
    let totals = Totals {
        input: count(&tokens["input"]),
        cached: count(&tokens["cache"]["read"]),
        created: count(&tokens["cache"]["write"]),
        created_1h: 0,
        output: count(&tokens["output"]) + reasoning,
        reasoning,
    };
    let cost = message["cost"].as_f64();
    let paid = cost.is_some_and(|cost| cost > 0.0);
    if totals.all() == 0 && !paid {
        return None;
    }
    let priced_as = match maker.as_str() {
        // LiteLLM knows this gateway's models under its own name.
        "opencode-go" if !model.contains('/') => Some(format!("opencode_go/{model}")),
        "nvidia" => nvidia_rate(&model),
        _ => None,
    };
    // OpenCode writes zero where it knows no price and where a subscription
    // pays, so only its own gateway's free models cost nothing.
    let free = matches!(maker.as_str(), "opencode" | "opencode-go")
        && (model.ends_with("-free")
            || matches!(
                format!("{maker}/{model}").as_str(),
                "opencode/big-pickle" | "opencode-go/beam-contributor"
            ));
    let id = if given.id.is_empty() {
        text(&message["id"])
    } else {
        given.id
    };
    let session = if given.session.is_empty() {
        text(&message["sessionID"])
    } else {
        given.session
    };
    Some(Record {
        provider: Provider::OpenCode,
        at,
        model: names.of(&model),
        priced_as: priced_as.map(|name| names.of(&name)),
        session: names.of(session),
        totals,
        cost: cost.filter(|cost| paid || (free && *cost == 0.0)),
        speed: Speed::Standard,
        calls: 0,
        unresolved: None,
        key: (!id.is_empty()).then(|| format!("opencode:{id}").into()),
    })
}

fn columns(database: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut statement = database.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = statement.query_map([], |row| row.get::<_, String>("name"))?;
    names.collect()
}

fn string(value: ValueRef<'_>) -> &str {
    value.as_str().unwrap_or_default()
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "times are kept to the millisecond"
)]
fn number(value: ValueRef<'_>) -> Option<i64> {
    match value {
        ValueRef::Integer(number) => Some(number),
        ValueRef::Real(number) => Some(number as i64),
        _ => None,
    }
}

/// A forked session copies its parent's messages up to the boundary, under new
/// ids but with their place (`seq`), time and data.
struct Fork {
    parent: String,
    copied_to: i64,
    created: i64,
}

fn forks(database: &Connection) -> rusqlite::Result<HashMap<String, Fork>> {
    let mut statement = database.prepare(
        "SELECT fork.id, fork.fork_session_id AS parent, fork.time_created AS created,
           (SELECT MAX(copied.seq) FROM session_message AS copied
            WHERE copied.session_id = fork.fork_session_id
              AND CASE json_extract(fork.fork_boundary, '$.type')
                WHEN 'through' THEN copied.seq <= boundary.seq
                WHEN 'before' THEN copied.seq < boundary.seq
              END) AS last_copied_seq
         FROM session_v2 AS fork
         JOIN session_message AS boundary
           ON boundary.session_id = fork.fork_session_id
          AND boundary.id = json_extract(fork.fork_boundary, '$.messageID')
         WHERE fork.fork_session_id IS NOT NULL AND json_valid(fork.fork_boundary)",
    )?;
    let mut rows = statement.query([])?;
    let mut forks = HashMap::new();
    while let Some(row) = rows.next()? {
        let (Some(copied_to), Some(created)) = (number(row.get_ref(3)?), number(row.get_ref(2)?))
        else {
            continue;
        };
        let fork = Fork {
            parent: string(row.get_ref(1)?).to_owned(),
            copied_to,
            created,
        };
        forks.insert(string(row.get_ref(0)?).to_owned(), fork);
    }
    Ok(forks)
}

/// The session and place a message was first written at.
fn original(forks: &HashMap<String, Fork>, session: &str, seq: i64, at: i64) -> String {
    let mut visited = HashSet::new();
    let mut session = session;
    while let Some(fork) = forks.get(session) {
        if seq > fork.copied_to || at >= fork.created || !visited.insert(session.to_owned()) {
            break;
        }
        session = &fork.parent;
    }
    format!("{session}:{seq}")
}

struct Database {
    records: Vec<Record>,
    missing_tables: bool,
}

/// The records of a database since `since`, reading only what the columns say.
fn read_database(path: &Path, since: i64, names: &mut Names) -> rusqlite::Result<Database> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut database = Connection::open_with_flags(path, flags)?;
    // A live writer is not waited for.
    database.busy_timeout(Duration::from_millis(100))?;
    let database = database.transaction()?;
    let tables: HashSet<String> = database
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let missing_tables = !tables.contains("message") && !tables.contains("session_message");
    let has = |table: &str, column: &str| -> rusqlite::Result<bool> {
        Ok(tables.contains(table) && columns(&database, table)?.contains(column))
    };
    let forks = if has("session_message", "seq")? && has("session_v2", "fork_boundary")? {
        forks(&database)?
    } else {
        HashMap::new()
    };
    let mut records = Vec::new();
    let mut originals = HashSet::new();
    for table in ["message", "session_message"] {
        if !tables.contains(table) {
            continue;
        }
        let columns = columns(&database, table)?;
        let time = if columns.contains("time_created") {
            "time_created"
        } else {
            "NULL"
        };
        let seq = if table == "session_message" && !forks.is_empty() && columns.contains("seq") {
            "seq"
        } else {
            "NULL"
        };
        let mut predicates = vec![
            "CASE WHEN typeof(data) = 'text' AND json_valid(data)
               THEN json_type(data, '$.role') IS NULL OR data ->> '$.role' = 'assistant' END",
        ];
        // OpenCode 2 records a compaction request's spend on its message.
        if table == "session_message" {
            predicates.push("type IN ('assistant', 'compaction')");
        }
        if time != "NULL" {
            predicates.push("time_created >= ?1");
        }
        let sql = format!(
            "SELECT id, session_id, {time} AS created, {seq} AS seq, json_object(
               'tokens', data -> '$.tokens', 'cost', data -> '$.cost',
               'model', data -> '$.model', 'modelID', data -> '$.modelID',
               'providerID', data -> '$.providerID',
               'time', data -> '$.time', 'id', data -> '$.id', 'sessionID', data -> '$.sessionID'
             ) AS data
             FROM {table} WHERE {} ORDER BY rowid",
            predicates.join(" AND ")
        );
        let mut statement = database.prepare(&sql)?;
        let mut rows = if time == "NULL" {
            statement.query([])?
        } else {
            statement.query([since])?
        };
        while let Some(row) = rows.next()? {
            let given = Given {
                id: string(row.get_ref(0)?),
                session: string(row.get_ref(1)?),
                at: number(row.get_ref(2)?),
            };
            let Some(record) = parse(string(row.get_ref(4)?), &given, names) else {
                continue;
            };
            if let Some(seq) = number(row.get_ref(3)?)
                && !originals.insert(original(&forks, &record.session, seq, record.at))
            {
                continue;
            }
            if record.at >= since {
                records.push(record);
            }
        }
    }
    Ok(Database {
        records,
        missing_tables,
    })
}

#[derive(Default)]
struct Found {
    files: Vec<Arc<Transcript>>,
    seen: HashSet<Box<str>>,
    /// Something that holds history is there.
    any: bool,
    failed: bool,
}

impl Found {
    fn add(&mut self, records: Vec<Record>) {
        self.files.push(Arc::new(Transcript {
            records,
            malformed: Vec::new(),
        }));
    }

    fn databases(&mut self, root: &Path, since: i64, cache: &mut Databases, names: &mut Names) {
        let listed = match fs::read_dir(root) {
            Ok(entries) => entries.flatten().collect(),
            Err(error) => {
                self.failed |= error.kind() != io::ErrorKind::NotFound;
                Vec::new()
            }
        };
        let mut databases: Vec<String> = listed
            .into_iter()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| is_database(name))
            .collect();
        databases.sort_by(|a, b| in_order(a, b));
        for name in &databases {
            self.any = true;
            let path = root.join(name);
            // Taken before the read, so that a write that races it reads again.
            let wal = root.join(format!("{name}-wal"));
            let stamp = format!("{}/{}", stamp(&path), stamp(&wal));
            let known = cache
                .held
                .get(&path)
                .filter(|held| held.stamp == stamp && held.since <= since);
            let mut records = Vec::new();
            if let Some(held) = known {
                self.failed |= held.missing_tables;
                for record in &held.records {
                    take(&mut records, &mut self.seen, record, since);
                }
            } else {
                match read_database(&path, since, names) {
                    Ok(read) => {
                        self.failed |= read.missing_tables;
                        for record in &read.records {
                            take(&mut records, &mut self.seen, record, since);
                        }
                        let snapshot = Snapshot {
                            stamp,
                            since,
                            missing_tables: read.missing_tables,
                            records: read.records,
                        };
                        cache.held.insert(path, snapshot);
                        cache.changed = true;
                    }
                    Err(error) => {
                        tracing::debug!(%error, "an OpenCode database cannot be read");
                        self.failed = true;
                    }
                }
            }
            self.add(records);
        }
        // What a database that is gone held is not counted.
        if !self.failed {
            let held = cache.held.len();
            cache.held.retain(|path, _| {
                path.parent() != Some(root)
                    || databases
                        .iter()
                        .any(|name| path.file_name() == Some(name.as_ref()))
            });
            cache.changed |= cache.held.len() < held;
        }
    }

    /// The messages of versions before the database, one file each.
    fn files(&mut self, root: &Path, since: i64, names: &mut Names) {
        let mut folders = vec![root.join("storage/message")];
        while let Some(folder) = folders.pop() {
            let entries = match fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(error) => {
                    self.failed |= error.kind() != io::ErrorKind::NotFound;
                    continue;
                }
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_unstable_by_key(fs::DirEntry::file_name);
            for entry in entries {
                let path = entry.path();
                // A link is never followed here.
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    folders.push(path);
                    continue;
                }
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
                    continue;
                };
                if !kind.is_file() {
                    continue;
                }
                let seen = self.seen.contains(format!("opencode:{id}").as_str());
                if self.any && seen {
                    continue;
                }
                let metadata = match fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        self.failed |= error.kind() != io::ErrorKind::NotFound;
                        continue;
                    }
                };
                // A message is not written after its file was.
                let old = crate::scan::modified(&metadata) < since;
                if self.any && old {
                    continue;
                }
                self.any = true;
                if seen || old {
                    continue;
                }
                let mut records = Vec::new();
                match fs::read(&path) {
                    Ok(source) => {
                        let given = Given {
                            id,
                            ..Given::default()
                        };
                        let source = String::from_utf8_lossy(&source);
                        if let Some(record) = parse(&source, &given, names) {
                            take(&mut records, &mut self.seen, &record, since);
                        }
                    }
                    Err(error) => self.failed |= error.kind() != io::ErrorKind::NotFound,
                }
                self.add(records);
            }
        }
    }
}

/// What the OpenCode data folder `root` held since `since`. Blocks.
pub(crate) fn read(root: &Path, since: i64, cache: &mut Databases, names: &mut Names) -> Folder {
    let mut found = Found::default();
    found.databases(root, since, cache, names);
    found.files(root, since, names);
    Folder {
        missing: !found.any && !found.failed,
        files: found.files,
        note: found.failed.then_some(UNREAD),
        ..Folder::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstreams_saved_databases_are_read_and_written_as_they_are() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/fixtures/usage.json")).expect("json");
        let theirs = &recorded["kept"]["saved"]["usage-opencode-cache-v1.json"];
        let mut read = Databases::default();
        let whole = read.decode(theirs.to_string().as_bytes(), &mut Names::default());
        assert_eq!(whole, Some(true));
        assert!(read.held.values().any(|held| !held.records.is_empty()));
        let mut again = Databases::default();
        let ours = read.encode().expect("written");
        assert_eq!(
            again.decode(ours.as_bytes(), &mut Names::default()),
            Some(true)
        );
        assert_eq!(again.encode().expect("written"), ours);
        let value = |text: &str| serde_json::from_str::<Value>(text).expect("json");
        let rows = |document: &Value| {
            let databases = document["databases"].as_object().expect("databases");
            let count = |d: &Value| d["r"].as_array().map_or(0, Vec::len);
            databases.values().map(count).sum::<usize>()
        };
        assert_eq!(rows(&value(&ours)), rows(theirs));
    }
}
