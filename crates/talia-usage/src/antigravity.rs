//! What Antigravity used (`provider/Drivers/antigravityUsageReader.ts`): the
//! protocol buffers in its conversation databases.

use std::collections::{HashMap, HashSet};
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
use talia_prims::collate::locale_compare;
use talia_prims::js;

use crate::records::{Names, Provider, Record, Speed, Totals};
use crate::scan::{Folder, Transcript};

const UNREAD: &str = "Some Antigravity history could not be read.";

/// A field of a protocol buffer: a number or bytes.
enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

struct Fields<'a>(HashMap<u64, Vec<Field<'a>>>);

/// The data is not what Antigravity writes.
struct Broken;

fn varint(bytes: &[u8], at: &mut usize) -> Result<u64, Broken> {
    let mut value: u128 = 0;
    for shift in (0..70).step_by(7) {
        let byte = *bytes.get(*at).ok_or(Broken)?;
        *at += 1;
        if shift == 63 && byte > 1 {
            return Err(Broken);
        }
        value |= u128::from(byte & 127) << shift;
        if byte < 128 {
            return u64::try_from(value).map_err(|_| Broken);
        }
    }
    Err(Broken)
}

impl<'a> Fields<'a> {
    fn of(bytes: &'a [u8]) -> Result<Self, Broken> {
        let mut at = 0;
        let mut found: HashMap<u64, Vec<Field<'a>>> = HashMap::new();
        while at < bytes.len() {
            let tag = varint(bytes, &mut at)?;
            let (number, wire) = (tag / 8, tag % 8);
            if number == 0 {
                return Err(Broken);
            }
            let field = match wire {
                0 => Field::Number(varint(bytes, &mut at)?),
                1 | 2 | 5 => {
                    let length = match wire {
                        2 => varint(bytes, &mut at)?,
                        1 => 8,
                        _ => 4,
                    };
                    let length = usize::try_from(length).map_err(|_| Broken)?;
                    let end = at.checked_add(length).ok_or(Broken)?;
                    let part = bytes.get(at..end).ok_or(Broken)?;
                    at = end;
                    // Only the length-delimited ones are ever looked at.
                    if wire != 2 {
                        continue;
                    }
                    Field::Bytes(part)
                }
                _ => return Err(Broken),
            };
            found.entry(number).or_default().push(field);
        }
        Ok(Self(found))
    }

    fn number(&self, key: u64) -> u64 {
        match self.0.get(&key).and_then(|fields| fields.first()) {
            // What a double cannot hold counts as nothing.
            Some(Field::Number(number)) if *number < 1 << 53 => *number,
            _ => 0,
        }
    }

    fn bytes(&self, key: u64) -> Option<&'a [u8]> {
        match self.0.get(&key).and_then(|fields| fields.first()) {
            Some(Field::Bytes(bytes)) => Some(bytes),
            _ => None,
        }
    }

    fn nested(&self, key: u64) -> Result<Fields<'a>, Broken> {
        match self.bytes(key) {
            Some(bytes) => Fields::of(bytes),
            None => Ok(Fields(HashMap::new())),
        }
    }

    fn text(&self, key: u64) -> Result<&'a str, Broken> {
        let bytes = self.bytes(key).unwrap_or_default();
        std::str::from_utf8(bytes).map(js::trim).map_err(|_| Broken)
    }

    /// A `google.protobuf.Timestamp` in milliseconds.
    fn timestamp(&self) -> Option<i64> {
        let seconds = i64::try_from(self.number(1)).ok().filter(|s| *s > 0)?;
        let millis = i64::try_from(self.number(2) / 1_000_000).ok()?;
        seconds.checked_mul(1000)?.checked_add(millis)
    }
}

/// Names for records that carry only a number; newer names are learned from the
/// databases.
const MODEL_IDS: &[(u64, &str)] = &[
    (246, "gemini-2.5-pro"),
    (312, "gemini-2.5-flash"),
    (313, "gemini-2.5-flash-thinking"),
    (329, "gemini-2.5-flash-thinking"),
    (330, "gemini-2.5-flash-lite"),
    (281, "claude-sonnet-4"),
    (282, "claude-sonnet-4"),
    (290, "claude-opus-4"),
    (291, "claude-opus-4"),
    (333, "claude-sonnet-4-5"),
    (334, "claude-sonnet-4-5"),
    (340, "claude-haiku-4-5"),
    (341, "claude-haiku-4-5"),
    (342, "gpt-oss-120b-medium"),
    (1026, "claude-opus-4-6"),
    (1035, "claude-sonnet-4-6"),
    (1016, "gemini-3.1-pro"),
    (1036, "gemini-3.1-pro"),
    (1037, "gemini-3.1-pro"),
    (1018, "gemini-3-flash-preview"),
    (1084, "gemini-3-flash-preview"),
    (1047, "gemini-3-flash-preview"),
    (1020, "gemini-3.5-flash-medium"),
    (1021, "gemini-3.1-flash-image"),
    (1050, "gemini-3.1-flash-lite"),
    (1071, "gemini-3.6-flash-high"),
    (1072, "gemini-3.6-flash-medium"),
    (1073, "gemini-3.6-flash-low"),
    (1132, "gemini-3.5-flash-high"),
    (1133, "gemini-3.5-flash-high"),
    (1187, "gemini-3.5-flash-extra-low"),
    (1196, "gemini-3.6-flash"),
    (1266, "gemini-3.6-flash"),
    (1298, "gemini-3.7-flash-high"),
    (1299, "gemini-3.7-flash-medium"),
    (1300, "gemini-3.7-flash-low"),
    (1301, "gemini-3.7-flash-tiered"),
    (1318, "gemini-3.8-flash-high"),
    (1319, "gemini-3.8-flash-medium"),
    (1320, "gemini-3.8-flash-low"),
    (1322, "gemini-3.8-flash-tiered"),
    (1402, "claude-opus-5-5"),
    (1417, "gemini-4-argon"),
    (1418, "gemini-4-argon"),
    (1419, "gemini-4-argon"),
    (1427, "gemini-4-carbon"),
    (1437, "gemini-4-carbon"),
    (1525, "gemini-4-hydrogen"),
    (1526, "gemini-4-hydrogen"),
    (1527, "gemini-4-hydrogen"),
    (1532, "gemini-4-neon"),
    (1533, "gemini-4-neon"),
    (1537, "gemini-pro-orchestrator-neon"),
    (1667, "gemini-pro-orchestrator"),
    (1669, "gemini-4-hydrogen-orchestrator"),
    (1681, "gemini-pro-orchestrator-argon"),
];

/// `^gemini-3-flash-(?:agent(?:-[ab])?|[ab])$`
fn is_flash_agent(model: &str) -> bool {
    model
        .strip_prefix("gemini-3-flash-")
        .is_some_and(|rest| matches!(rest, "agent" | "agent-a" | "agent-b" | "a" | "b"))
}

/// `antigravityRateModel`: the variants of effort and routing cost what their
/// model costs.
pub(crate) fn rate_model(model: &str) -> String {
    const SUFFIXES: [&str; 12] = [
        "extra-low",
        "low",
        "medium",
        "high",
        "tiered",
        "control",
        "thinking",
        "agent",
        "orchestrator",
        "trial",
        "n",
        "r",
    ];
    let short = model.starts_with("gemini-") && (model.ends_with("-b") || model.ends_with("-h"));
    let base = if short {
        &model[..model.len() - 2]
    } else {
        SUFFIXES
            .iter()
            .find_map(|suffix| model.strip_suffix(suffix)?.strip_suffix('-'))
            .unwrap_or(model)
    };
    let named = match () {
        () if is_flash_agent(model) => "gemini-3.5-flash",
        () if model == "gemini-3.7-flash-safety-le" => "gemini-3.7-flash",
        () if model == "gemini-pro-orchestrator-neon" => "gemini-4-neon",
        () if model == "gemini-pro-orchestrator-argon"
            || model == "gemini-pro-orchestrator-g1-pro" =>
        {
            "gemini-4-argon"
        }
        () if model == "gemini-pro-orchestrator" => "gemini-4-carbon",
        () if base == "gemini-3-flash" => "gemini-3-flash-preview",
        () => base,
    };
    named.to_owned()
}

/// A name as it is shown, from the name in the database.
fn model_name(name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    let mut text = js::to_lower_case(name);
    // "Name (Effort)" is "name-effort".
    let trimmed = text.trim_end_matches(js::is_js_whitespace);
    if let Some(inner) = trimmed.strip_suffix(')')
        && let Some(open) = inner.rfind('(')
        && !inner[open + 1..].contains(')')
    {
        let head = inner[..open].trim_end_matches(js::is_js_whitespace);
        text = format!("{head}-{}", &inner[open + 1..]);
    }
    let mut spaced = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if js::is_js_whitespace(c) {
            if !space {
                spaced.push('-');
            }
            space = true;
        } else {
            spaced.push(c);
            space = false;
        }
    }
    let Some(rest) = spaced.strip_prefix("claude-") else {
        return spaced;
    };
    // "claude-4.5-sonnet" is "claude-sonnet-4-5".
    let digits =
        |text: &str| text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let mut end = digits(rest);
    if end > 0 && rest[end..].starts_with('.') && digits(&rest[end + 1..]) > 0 {
        end += 1 + digits(&rest[end + 1..]);
    }
    let family = ["sonnet", "opus", "haiku"].into_iter().find(|family| {
        end > 0
            && rest[end..]
                .strip_prefix('-')
                .is_some_and(|after| after.starts_with(family))
    });
    let renamed = match family {
        Some(family) => format!(
            "claude-{family}-{}{}",
            &rest[..end],
            &rest[end + 1 + family.len()..]
        ),
        None => spaced.clone(),
    };
    renamed.replace('.', "-")
}

/// A name that says which model it is.
fn is_concrete(model: &str) -> bool {
    let digit = |rest: &str| rest.starts_with(|c: char| c.is_ascii_digit());
    let named = model.strip_prefix("gemini-").is_some_and(digit)
        || ["claude-sonnet-", "claude-opus-", "claude-haiku-"]
            .into_iter()
            .any(|prefix| model.strip_prefix(prefix).is_some_and(digit))
        || model.starts_with("gpt-");
    named && !is_flash_agent(model)
}

/// What one number stands for: a name, or nothing when two disagree.
type Models = IndexMap<u64, Option<String>>;

fn remember(models: &mut Models, id: u64, model: Option<&str>) {
    let Some(held) = models.get(&id) else {
        models.insert(id, model.map(str::to_owned));
        return;
    };
    let differs = match (held.as_deref(), model) {
        (Some(held), Some(model)) => held != model && rate_model(held) != rate_model(model),
        (held, model) => held != model,
    };
    if differs {
        models.insert(id, None);
    }
}

struct Usage<'a> {
    fields: Fields<'a>,
}

struct Metadata<'a> {
    model: String,
    model_id: u64,
    at: Option<i64>,
    usages: Vec<Usage<'a>>,
}

/// A row of `gen_metadata` or, when `step`, of `steps`.
fn metadata(bytes: &[u8], step: bool) -> Result<Metadata<'_>, Broken> {
    let root = Fields::of(bytes)?;
    if !step && root.bytes(1).is_none() {
        return Err(Broken);
    }
    let data = if step { root } else { root.nested(1)? };
    let part;
    let model = if step {
        part = data.nested(24)?;
        &part
    } else {
        &data
    };
    let mut usages = Vec::new();
    let primary = match data.bytes(if step { 9 } else { 4 }) {
        Some(bytes) => Some(Fields::of(bytes)?),
        None => None,
    };
    let primary_id = primary.as_ref().map_or(0, |usage| usage.number(1));
    usages.extend(primary.map(|fields| Usage { fields }));
    for retry in data
        .0
        .get(&if step { 28 } else { 17 })
        .into_iter()
        .flatten()
    {
        let Field::Bytes(retry) = retry else {
            return Err(Broken);
        };
        if let Some(usage) = Fields::of(retry)?.bytes(2) {
            usages.push(Usage {
                fields: Fields::of(usage)?,
            });
        }
    }
    let names = [
        model_name(model.text(if step { 12 } else { 19 })?),
        model_name(model.text(if step { 8 } else { 21 })?),
    ];
    let name = names
        .iter()
        .find(|name| is_concrete(name))
        .or_else(|| {
            names.iter().find(|name| {
                !name.is_empty() && !name.starts_with("model_") && !name.starts_with("model-")
            })
        })
        .cloned()
        .unwrap_or_default();
    let id = model.number(if step { 1 } else { 3 });
    let at = if step {
        match data.nested(8)?.timestamp() {
            Some(at) => Some(at),
            None => data.nested(1)?.timestamp(),
        }
    } else {
        data.nested(9)?.nested(4)?.timestamp()
    };
    Ok(Metadata {
        model: name,
        model_id: if id == 0 { primary_id } else { id },
        at,
        usages,
    })
}

/// A request that may be counted, before the databases are put together.
struct Candidate {
    record: Record,
    model_id: u64,
    /// How sure the name is.
    model_quality: u8,
    keys: Vec<String>,
    time_quality: u8,
}

/// What one database holds.
struct Data {
    candidates: Vec<Candidate>,
    models: Models,
}

/// The rows of a table in the order of `idx`, their blobs read.
fn rows(database: &Connection, sql: &str, skip_null: bool) -> Result<Vec<(i64, Vec<u8>)>, Broken> {
    let mut statement = database.prepare(sql).map_err(|_| Broken)?;
    let mut rows = statement.query([]).map_err(|_| Broken)?;
    let mut found = Vec::new();
    while let Some(row) = rows.next().map_err(|_| Broken)? {
        let data = row.get_ref(1).map_err(|_| Broken)?;
        if skip_null && matches!(data, ValueRef::Null) {
            continue;
        }
        let ValueRef::Integer(idx) = row.get_ref(0).map_err(|_| Broken)? else {
            return Err(Broken);
        };
        let ValueRef::Blob(data) = data else {
            return Err(Broken);
        };
        found.push((idx, data.to_vec()));
    }
    found.sort_by_key(|(idx, _)| *idx);
    Ok(found)
}

fn entries(rows: &[(i64, Vec<u8>)], step: bool) -> Result<Vec<(i64, Metadata<'_>)>, Broken> {
    rows.iter()
        .map(|(idx, data)| Ok((*idx, metadata(data, step)?)))
        .collect()
}

/// `readDatabase`; `None` for a database that holds no conversation.
fn read_database(
    path: &Path,
    session: &str,
    fallback: i64,
    names: &mut Names,
) -> Result<Option<Data>, Broken> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut database = Connection::open_with_flags(path, flags).map_err(|_| Broken)?;
    database
        .busy_timeout(Duration::from_millis(100))
        .map_err(|_| Broken)?;
    let database = database.transaction().map_err(|_| Broken)?;
    let tables: HashSet<String> = database
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(|_| Broken)?;
    if !tables.contains("gen_metadata") && !tables.contains("steps") {
        return Ok(None);
    }
    let generations = if tables.contains("gen_metadata") {
        rows(
            &database,
            "SELECT idx, data FROM gen_metadata ORDER BY rowid",
            false,
        )?
    } else {
        Vec::new()
    };
    let mut trajectory = None;
    if tables.contains("trajectory_metadata_blob") {
        let mut statement = database
            .prepare("SELECT data FROM trajectory_metadata_blob")
            .map_err(|_| Broken)?;
        let mut found = statement.query([]).map_err(|_| Broken)?;
        while let Some(row) = found.next().map_err(|_| Broken)? {
            if trajectory.is_some() {
                break;
            }
            let ValueRef::Blob(data) = row.get_ref(0).map_err(|_| Broken)? else {
                return Err(Broken);
            };
            trajectory = Fields::of(data)?.nested(2)?.timestamp();
        }
    }
    let steps = if tables.contains("steps") {
        rows(
            &database,
            "SELECT idx, metadata FROM steps ORDER BY rowid",
            true,
        )?
    } else {
        Vec::new()
    };
    let generations = entries(&generations, false)?;
    let steps = entries(&steps, true)?;
    let mut models = Models::new();
    for (_, entry) in generations.iter().chain(&steps) {
        if entry.model_id > 0 && is_concrete(&entry.model) {
            remember(&mut models, entry.model_id, Some(&entry.model));
        }
    }
    let by_idx: HashMap<i64, &Metadata<'_>> = generations
        .iter()
        .map(|(idx, entry)| (*idx, entry))
        .collect();
    let mut candidates = Vec::new();
    for (source, entries) in [("step", &steps), ("generation", &generations)] {
        for (index, (idx, entry)) in entries.iter().enumerate() {
            for (nth, usage) in entry.usages.iter().enumerate() {
                let usage = &usage.fields;
                let model_id = match usage.number(1) {
                    0 => entry.model_id,
                    id => id,
                };
                let generation = if source == "step" {
                    by_idx.get(idx).copied()
                } else {
                    None
                };
                // A retry may use another model than the step around it.
                let matches = |other: &Metadata<'_>| model_id == 0 || other.model_id == model_id;
                let model = if matches(entry) && !entry.model.is_empty() {
                    entry.model.as_str()
                } else {
                    generation
                        .filter(|generation| matches(generation))
                        .map_or("", |generation| generation.model.as_str())
                };
                let thinking = usage.number(9);
                let output = usage.number(3).max(thinking + usage.number(10));
                let totals = Totals {
                    input: usage.number(2),
                    cached: usage.number(5),
                    created: usage.number(4),
                    created_1h: 0,
                    output,
                    reasoning: output.min(thinking),
                };
                if totals.all() == 0 {
                    continue;
                }
                let mut keys = Vec::new();
                for key in [11, 12, 7] {
                    let id = usage.text(key)?;
                    if !id.is_empty() {
                        keys.push(format!("antigravity:{key}:{id}"));
                    }
                }
                let key = keys
                    .first()
                    .cloned()
                    .unwrap_or_else(|| format!("antigravity:{session}:{source}:{index}:{nth}"));
                candidates.push(Candidate {
                    record: Record {
                        provider: Provider::Antigravity,
                        at: entry.at.or(trajectory).unwrap_or(fallback),
                        model: names.of(model),
                        priced_as: None,
                        session: names.of(session),
                        totals,
                        cost: None,
                        speed: Speed::Standard,
                        calls: 0,
                        unresolved: None,
                        key: Some(key.into()),
                    },
                    model_id,
                    model_quality: if is_concrete(model) {
                        4
                    } else {
                        u8::from(!model.is_empty())
                    },
                    keys,
                    time_quality: if entry.at.is_some() {
                        2
                    } else {
                        u8::from(trajectory.is_some())
                    },
                });
            }
        }
    }
    Ok(Some(Data { candidates, models }))
}

/// Requests that share an id are one (`resolveCandidates`).
struct Group {
    record: Record,
    model_quality: u8,
    time_quality: u8,
    parent: usize,
    size: usize,
    /// The one that came first.
    owner: usize,
    file: usize,
}

fn find(groups: &mut [Group], mut index: usize) -> usize {
    let mut root = index;
    while groups[root].parent != root {
        root = groups[root].parent;
    }
    while index != root {
        let parent = groups[index].parent;
        groups[index].parent = root;
        index = parent;
    }
    root
}

fn merge(groups: &mut [Group], left: usize, right: usize) {
    let (mut a, mut b) = (find(groups, left), find(groups, right));
    if a == b {
        return;
    }
    if groups[a].size < groups[b].size {
        std::mem::swap(&mut a, &mut b);
    }
    let (target, source) = (&groups[a], &groups[b]);
    let first = if target.owner < source.owner { a } else { b };
    let named = match source.model_quality.cmp(&target.model_quality) {
        std::cmp::Ordering::Equal => first,
        std::cmp::Ordering::Greater => b,
        std::cmp::Ordering::Less => a,
    };
    let better_time = source.time_quality > target.time_quality
        || (source.time_quality == target.time_quality && source.record.at < target.record.at);
    let timed = if better_time { b } else { a };
    let (x, y) = (&target.record.totals, &source.record.totals);
    let totals = Totals {
        input: x.input.max(y.input),
        cached: x.cached.max(y.cached),
        created: x.created.max(y.created),
        created_1h: 0,
        output: x.output.max(y.output),
        reasoning: x.reasoning.max(y.reasoning),
    };
    let mut record = groups[first].record.clone();
    record.model = Arc::clone(&groups[named].record.model);
    record.at = groups[timed].record.at;
    record.totals = totals;
    let time_quality = groups[timed].time_quality;
    let model_quality = groups[named].model_quality;
    let (owner, file) = (groups[first].owner, groups[first].file);
    let size = groups[b].size;
    groups[b].parent = a;
    let target = &mut groups[a];
    target.record = record;
    target.time_quality = time_quality;
    target.model_quality = model_quality;
    target.owner = owner;
    target.file = file;
    target.size += size;
}

/// The records of each database, when all of them are put together.
fn resolve(databases: &[&Data], names: &mut Names) -> Vec<Vec<Record>> {
    let mut models = Models::new();
    for data in databases {
        for (id, model) in &data.models {
            remember(&mut models, *id, model.as_deref());
        }
    }
    let mut identities: HashMap<&str, usize> = HashMap::new();
    let mut groups: Vec<Group> = Vec::new();
    for (file, data) in databases.iter().enumerate() {
        for candidate in &data.candidates {
            let learned = models.get(&candidate.model_id);
            let listed = match learned {
                Some(None) => None,
                _ => MODEL_IDS
                    .iter()
                    .find(|(id, _)| *id == candidate.model_id)
                    .map(|(_, name)| *name),
            };
            let learned = learned.and_then(Option::as_deref);
            let own = &candidate.record.model;
            let model = if candidate.model_quality == 4 && !own.is_empty() {
                Arc::clone(own)
            } else if let Some(model) = learned.or(listed) {
                names.of(model)
            } else if !own.is_empty() {
                Arc::clone(own)
            } else if candidate.model_id > 0 {
                names.of(&format!("antigravity-model-{}", candidate.model_id))
            } else {
                names.of("antigravity-unknown")
            };
            let mut record = candidate.record.clone();
            record.model = model;
            let index = groups.len();
            groups.push(Group {
                record,
                model_quality: match () {
                    () if candidate.model_quality == 4 => 4,
                    () if learned.is_some() => 3,
                    () if listed.is_some() => 2,
                    () => candidate.model_quality,
                },
                time_quality: candidate.time_quality,
                parent: index,
                size: 1,
                owner: index,
                file,
            });
            for key in &candidate.keys {
                if let Some(existing) = identities.get(key.as_str()) {
                    merge(&mut groups, index, *existing);
                }
                identities.insert(key, index);
            }
        }
    }
    let mut files: Vec<Vec<Record>> = databases.iter().map(|_| Vec::new()).collect();
    for (index, group) in groups.into_iter().enumerate() {
        if group.parent == index {
            let mut record = group.record;
            let rate = rate_model(&record.model);
            record.priced_as = (*record.model != rate).then(|| names.of(&rate));
            files[group.file].push(record);
        }
    }
    files
}

struct Saved {
    fingerprint: String,
    data: Option<Data>,
}

/// The conversation databases read since the server started. What a deleted one
/// held is kept while any of it is recent enough.
#[derive(Default)]
pub(crate) struct Databases {
    held: HashMap<PathBuf, Saved>,
    /// Whether there is something to save.
    pub changed: bool,
}

/// `usage-antigravity-cache-v1.json`: the databases, with every name once.
#[derive(Serialize, Deserialize)]
struct Document {
    version: u64,
    strings: Vec<String>,
    databases: IndexMap<PathBuf, Value>,
}

const CACHE_VERSION: u64 = 3;

/// A candidate's fields, in upstream's order. The time is in milliseconds, and
/// has a fraction where upstream took it from the file.
type Row = (
    f64,
    usize,
    usize,
    u64,
    u64,
    u64,
    u64,
    u64,
    Option<String>,
    u64,
    u8,
    u8,
    Vec<String>,
);

#[derive(Serialize, Deserialize)]
struct Entry {
    /// The state of the database it was read from.
    f: String,
    /// It holds no conversation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    n: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    m: Option<Vec<(u64, Option<usize>)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    c: Option<Vec<Row>>,
}

impl Databases {
    pub(crate) fn encode(&self) -> serde_json::Result<String> {
        let mut strings: IndexSet<&str> = IndexSet::new();
        let mut intern = |text| strings.insert_full(text).0;
        let mut databases = IndexMap::new();
        let mut held: Vec<_> = self.held.iter().collect();
        held.sort_unstable_by_key(|(path, _)| *path);
        for (path, saved) in held {
            if path.to_str().is_none() {
                continue;
            }
            let models = saved.data.as_ref().map(|data| {
                let models = data.models.iter();
                models
                    .map(|(id, name)| (*id, name.as_deref().map(&mut intern)))
                    .collect()
            });
            let candidates = saved.data.as_ref().map(|data| {
                let rows = data.candidates.iter().map(|candidate| {
                    let record = &candidate.record;
                    let totals = &record.totals;
                    #[expect(clippy::cast_precision_loss, reason = "milliseconds fit")]
                    (
                        record.at as f64,
                        intern(&record.model),
                        intern(&record.session),
                        totals.input,
                        totals.cached,
                        totals.created,
                        totals.output,
                        totals.reasoning,
                        record.key.as_deref().map(str::to_owned),
                        candidate.model_id,
                        candidate.model_quality,
                        candidate.time_quality,
                        candidate.keys.clone(),
                    )
                });
                rows.collect()
            });
            let entry = Entry {
                f: saved.fingerprint.clone(),
                n: saved.data.is_none(),
                m: models,
                c: candidates,
            };
            databases.insert(path.clone(), serde_json::to_value(entry)?);
        }
        talia_json::to_string(&Document {
            version: CACHE_VERSION,
            strings: strings.into_iter().map(str::to_owned).collect(),
            databases,
        })
    }

    /// Takes what an earlier run saved; a damaged entry is left out whole.
    /// `None` when `text` is no such file, and whether all of it was taken.
    pub(crate) fn decode(&mut self, text: &[u8], names: &mut Names) -> Option<bool> {
        let document = serde_json::from_slice::<Document>(text).ok()?;
        if document.version != CACHE_VERSION {
            return None;
        }
        let mut whole = true;
        let strings = &document.strings;
        for (path, value) in document.databases {
            let Ok(entry) = serde_json::from_value::<Entry>(value) else {
                whole = false;
                continue;
            };
            let data = match (entry.n, entry.m, entry.c) {
                (true, ..) => Some(None),
                (false, Some(models), Some(rows)) => data(models, rows, strings, names).map(Some),
                _ => None,
            };
            match data {
                Some(data) => {
                    let saved = Saved {
                        fingerprint: entry.f,
                        data,
                    };
                    self.held.insert(path, saved);
                }
                None => whole = false,
            }
        }
        Some(whole)
    }
}

fn data(
    models: Vec<(u64, Option<usize>)>,
    rows: Vec<Row>,
    strings: &[String],
    names: &mut Names,
) -> Option<Data> {
    let models = models
        .into_iter()
        .map(|(id, name)| match name {
            Some(at) => Some((id, Some(strings.get(at)?.clone()))),
            None => Some((id, None)),
        })
        .collect::<Option<Models>>()?;
    let text = |at: usize| strings.get(at).map(String::as_str);
    let candidates = rows
        .into_iter()
        .map(|row| {
            let (at, model, session, input, cached, created, output, reasoning, key, ..) = &row;
            let record = Record {
                provider: Provider::Antigravity,
                at: at.trunc() as i64,
                model: names.of(text(*model)?),
                priced_as: None,
                session: names.of(text(*session)?),
                totals: Totals {
                    input: *input,
                    cached: *cached,
                    created: *created,
                    created_1h: 0,
                    output: *output,
                    reasoning: *reasoning,
                },
                cost: None,
                speed: Speed::Standard,
                calls: 0,
                unresolved: None,
                key: key.as_deref().map(Into::into),
            };
            let (.., model_id, model_quality, time_quality, keys) = row;
            Some(Candidate {
                record,
                model_id,
                model_quality,
                keys,
                time_quality,
            })
        })
        .collect::<Option<_>>()?;
    Some(Data { candidates, models })
}

struct Found {
    root: usize,
    path: PathBuf,
    canonical: PathBuf,
}

/// The `.db` files below a folder, links left out. Whether the folder could be
/// listed.
fn walk(
    root: usize,
    folder: &Path,
    canonical: &Path,
    seen: &mut HashSet<PathBuf>,
    found: &mut Vec<Found>,
    errors: &mut Vec<PathBuf>,
) -> bool {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                errors.push(folder.to_owned());
            }
            return false;
        }
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by(|a, b| {
        locale_compare(
            &a.file_name().to_string_lossy(),
            &b.file_name().to_string_lossy(),
        )
    });
    for entry in entries {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        if kind.is_dir() {
            walk(
                root,
                &entry.path(),
                &canonical.join(&name),
                seen,
                found,
                errors,
            );
        } else if kind.is_file() && name.to_string_lossy().ends_with(".db") {
            let canonical = canonical.join(&name);
            if seen.insert(canonical.clone()) {
                found.push(Found {
                    root,
                    path: entry.path(),
                    canonical,
                });
            }
        }
    }
    true
}

/// What tells one state of a database from another; `None` when it is gone.
fn fingerprint(path: &Path) -> Option<(String, i64)> {
    let part = |m: &fs::Metadata| {
        format!(
            "{}:{}.{}:{}.{}",
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec()
        )
    };
    let main = fs::metadata(path).ok()?;
    let mut name = path.as_os_str().to_owned();
    name.push("-wal");
    // Reading creates an empty one, which holds nothing.
    let wal = fs::metadata(PathBuf::from(name))
        .ok()
        .filter(|wal| wal.len() > 0)
        .map_or_else(|| "-".to_owned(), |wal| part(&wal));
    Some((
        format!("{}/{wal}", part(&main)),
        crate::scan::modified(&main),
    ))
}

/// The order of the walk, which decides between equals.
fn in_walk_order(roots: &[PathBuf], found: &mut [Found]) {
    let parts = |item: &Found| {
        let relative = item.canonical.strip_prefix(&roots[item.root]);
        let relative = relative.unwrap_or(&item.canonical);
        relative
            .iter()
            .map(|part| part.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    found.sort_by(|a, b| {
        a.root.cmp(&b.root).then_with(|| {
            let (a, b) = (parts(a), parts(b));
            a.iter()
                .zip(&b)
                .map(|(a, b)| locale_compare(a, b))
                .find(|order| order.is_ne())
                .unwrap_or_else(|| a.len().cmp(&b.len()))
        })
    });
}

/// The requests of the databases in `from`, those below each root apart.
fn collect(
    roots: &[PathBuf],
    from: &[Found],
    since: i64,
    cache: &Databases,
    names: &mut Names,
) -> Vec<Vec<Arc<Transcript>>> {
    let with: Vec<(usize, &Data)> = from
        .iter()
        .filter_map(|item| Some((item.root, cache.held.get(&item.canonical)?.data.as_ref()?)))
        .collect();
    let data: Vec<&Data> = with.iter().map(|(_, data)| *data).collect();
    let records = resolve(&data, names);
    let mut folders: Vec<Vec<Arc<Transcript>>> = roots.iter().map(|_| Vec::new()).collect();
    for ((root, _), mut records) in with.iter().zip(records) {
        records.retain(|record| record.at >= since);
        folders[*root].push(Arc::new(Transcript {
            records,
            malformed: Vec::new(),
        }));
    }
    folders
}

/// What was read before of the folders `roots`, without looking at them;
/// `None` when it says nothing since `since`.
pub(crate) fn remembered(
    roots: &[PathBuf],
    since: i64,
    cache: &Databases,
    names: &mut Names,
) -> Option<Vec<Folder>> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (index, root) in roots.iter().enumerate() {
        let under = cache.held.keys().filter(|path| path.starts_with(root));
        for canonical in under.filter(|path| seen.insert(*path)) {
            found.push(Found {
                root: index,
                path: canonical.clone(),
                canonical: canonical.clone(),
            });
        }
    }
    in_walk_order(roots, &mut found);
    let folders = collect(roots, &found, since, cache, names);
    let says = |file: &Arc<Transcript>| !file.records.is_empty();
    if !folders.iter().flatten().any(says) {
        return None;
    }
    let folders = folders
        .into_iter()
        .enumerate()
        .map(|(index, files)| Folder {
            missing: !found.iter().any(|item| item.root == index),
            files,
            ..Folder::default()
        });
    Some(folders.collect())
}

/// What the conversation folders `roots` held since `since`, one [`Folder`]
/// for each. What the databases of one say about the others counts for all.
/// Blocks.
pub(crate) fn read(
    roots: &[PathBuf],
    since: i64,
    keep_since: i64,
    cache: &mut Databases,
    names: &mut Names,
) -> Vec<Folder> {
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let there: Vec<bool> = roots
        .iter()
        .enumerate()
        .map(|(index, root)| {
            let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            walk(index, root, &canonical, &mut seen, &mut found, &mut errors)
        })
        .collect();

    // A deleted database counts on until none of it is recent enough.
    let mut gone = Vec::new();
    cache.held.retain(|canonical, saved| {
        if seen.contains(canonical) {
            return true;
        }
        let root = roots.iter().position(|root| canonical.starts_with(root));
        let recent = saved.data.as_ref().is_some_and(|data| {
            data.candidates
                .iter()
                .any(|candidate| candidate.record.at >= keep_since)
        });
        match root {
            Some(root) if recent => {
                gone.push(Found {
                    root,
                    path: canonical.clone(),
                    canonical: canonical.clone(),
                });
                true
            }
            _ => {
                cache.changed = true;
                false
            }
        }
    });

    let mut pending = Vec::new();
    for item in found {
        let Some((fingerprint, modified)) = fingerprint(&item.path) else {
            errors.push(item.path.clone());
            cache.changed |= cache.held.remove(&item.canonical).is_some();
            continue;
        };
        let known = cache
            .held
            .get(&item.canonical)
            .is_some_and(|saved| saved.fingerprint == fingerprint);
        if !known {
            let session = item.path.file_stem().unwrap_or_default().to_string_lossy();
            match read_database(&item.path, &session, modified, names) {
                Ok(data) => {
                    let saved = Saved { fingerprint, data };
                    cache.held.insert(item.canonical.clone(), saved);
                    cache.changed = true;
                }
                Err(Broken) => {
                    errors.push(item.path.clone());
                    cache.changed |= cache.held.remove(&item.canonical).is_some();
                    continue;
                }
            }
        }
        pending.push(item);
    }
    if !gone.is_empty() {
        pending.extend(gone);
        in_walk_order(roots, &mut pending);
    }
    let folders = collect(roots, &pending, since, cache, names);
    let gone_from: HashSet<usize> = pending.iter().map(|item| item.root).collect();
    roots
        .iter()
        .zip(there)
        .zip(folders)
        .enumerate()
        .map(|(index, ((root, listed), files))| {
            let failed = errors.iter().any(|error| error.starts_with(root));
            Folder {
                missing: !listed && !failed && !gone_from.contains(&index),
                files,
                note: failed.then_some(UNREAD),
                ..Folder::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an earlier run saved of a database that is now gone, with a time as
    /// upstream writes it.
    fn saved(root: &Path) -> Databases {
        let text = serde_json::json!({
            "version": CACHE_VERSION,
            "strings": ["a-model", "a-session"],
            "databases": { root.join("gone.db").to_string_lossy(): {
                "f": "as it was",
                "m": [],
                "c": [[1500.25, 0, 1, 1, 0, 0, 1, 0, null, 0, 0, 0, []]],
            } },
        });
        let mut databases = Databases::default();
        databases.decode(text.to_string().as_bytes(), &mut Names::default());
        databases
    }

    #[test]
    fn a_deleted_database_counts_until_it_is_older_than_what_is_kept() {
        let root = tempfile::tempdir().expect("a folder");
        let roots = [root.path().to_owned()];
        let mut cache = saved(&roots[0]);
        let records = |cache: &mut Databases, keep_since| {
            let folders = read(&roots, 0, keep_since, cache, &mut Names::default());
            let files = folders.iter().flat_map(|folder| &folder.files);
            files.map(|file| file.records.len()).sum::<usize>()
        };
        assert_eq!(records(&mut cache, 1500), 1);
        assert!(!cache.changed);
        assert_eq!(records(&mut cache, 1501), 0);
        assert!(cache.changed);
        assert!(cache.encode().is_ok_and(|text| !text.contains("gone.db")));
    }
}
