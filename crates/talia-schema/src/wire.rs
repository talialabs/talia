//! The two opt-in compact wire forms of upstream's snapshots:
//! `orchestrationV2IdTable.ts` (`compactIds`) and
//! `orchestrationV2ShellWire.ts` (`compactShell`). The export fails when either
//! file changes.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde::Deserialize;

use crate::ast::Literal;
use crate::js;
use crate::value::{Map, Value};

/// What upstream's `target` and `container` functions answer, by the value's
/// `kind`.
#[derive(Deserialize)]
struct ByKind<T> {
    d: T,
    by: HashMap<String, T>,
}

impl<T> ByKind<T> {
    fn of(&self, value: &Map) -> &T {
        value
            .get("kind")
            .and_then(Value::as_str)
            .and_then(|kind| self.by.get(kind))
            .unwrap_or(&self.d)
    }
}

fn has_ids(map: &Map) -> bool {
    matches!(map.get("ids"), Some(Value::Array(_)))
}

fn is_true(map: &Map, key: &str) -> bool {
    map.get(key) == Some(&Value::Bool(true))
}

/// The object `key` names: the value itself for `None`.
fn at<'a>(value: &'a mut Map, key: Option<&str>) -> Option<&'a mut Map> {
    match key {
        None => Some(value),
        Some(key) => match value.get_mut(key) {
            Some(Value::Object(inner)) => Some(inner),
            _ => None,
        },
    }
}

fn take_ids(value: &mut Map) -> Vec<Value> {
    match value.shift_remove("ids") {
        Some(Value::Array(ids)) => ids,
        _ => Vec::new(),
    }
}

/// `ids[index]`.
fn lookup(ids: &[Value], index: f64) -> Value {
    if index >= 0.0 && index.fract() == 0.0 && index < ids.len() as f64 {
        ids[index as usize].clone()
    } else {
        Value::Undefined
    }
}

// ---------------------------------------------------------------------------
// compactIds
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct RecordsAt {
    /// The property holding the records; `null` for the value itself.
    #[serde(default)]
    key: Option<String>,
    /// The value has no records.
    #[serde(default)]
    none: bool,
}

#[derive(Deserialize)]
pub(crate) struct RecordIds {
    at: ByKind<RecordsAt>,
}

fn is_id_key(key: &str) -> bool {
    key == "id" || key.ends_with("Id")
}

/// The ids in order of first use. Strings and numbers are told apart.
#[derive(Default)]
struct IdTable {
    ids: Vec<Value>,
    index: HashMap<(bool, String), usize>,
}

impl IdTable {
    fn refer(&mut self, value: &mut Value) {
        let key = match value {
            Value::String(text) => (true, text.clone()),
            Value::Number(number) => (false, js::number_to_string(*number)),
            _ => return,
        };
        let next = self.ids.len();
        let position = *self.index.entry(key).or_insert(next);
        if position == next {
            self.ids.push(value.clone());
        }
        *value = Value::Number(position as f64);
    }

    fn record(&mut self, record: &mut Map) {
        for (key, value) in record.iter_mut() {
            if is_id_key(key) {
                self.refer(value);
            } else if let (true, Value::Array(items)) = (key.ends_with("Ids"), &mut *value) {
                items.iter_mut().for_each(|item| self.refer(item));
            } else if let (true, Value::Object(item)) = (key == "item", value) {
                self.record(item);
            }
        }
    }
}

fn expand_record(record: &mut Map, ids: &[Value]) {
    for (key, value) in record.iter_mut() {
        match value {
            Value::Number(index) => {
                if is_id_key(key) {
                    *value = lookup(ids, *index);
                }
            }
            Value::Array(items) => {
                if key.ends_with("Ids") {
                    for item in items {
                        if let Value::Number(index) = item {
                            *item = lookup(ids, *index);
                        }
                    }
                }
            }
            Value::Object(item) if key == "item" => expand_record(item, ids),
            _ => {}
        }
    }
}

/// Runs `f` on every record of a container.
fn each_record(container: &mut Map, mut f: impl FnMut(&mut Map)) {
    for value in container.values_mut() {
        match value {
            Value::Array(records) => {
                for record in records {
                    if let Value::Object(record) = record {
                        f(record);
                    }
                }
            }
            Value::Object(record) => f(record),
            _ => {}
        }
    }
}

impl RecordIds {
    pub(crate) fn expand(&self, value: Value) -> Value {
        match value {
            Value::Object(mut raw) if has_ids(&raw) => {
                let ids = take_ids(&mut raw);
                let place = self.at.of(&raw);
                if !place.none
                    && let Some(target) = at(&mut raw, place.key.as_deref())
                {
                    each_record(target, |record| expand_record(record, &ids));
                }
                Value::Object(raw)
            }
            other => other,
        }
    }

    pub(crate) fn intern(&self, value: Value) -> Value {
        match value {
            Value::Object(mut rest) if is_true(&rest, "idTable") => {
                rest.shift_remove("idTable");
                let place = self.at.of(&rest);
                let mut table = IdTable::default();
                if !place.none
                    && let Some(target) = at(&mut rest, place.key.as_deref())
                {
                    each_record(target, |record| table.record(record));
                    rest.insert("ids".to_owned(), Value::Array(table.ids));
                }
                Value::Object(rest)
            }
            other => other,
        }
    }
}

// ---------------------------------------------------------------------------
// compactShell
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum Target {
    Snapshot {
        key: Option<String>,
        empty_arrays: Vec<String>,
    },
    Thread {
        key: String,
    },
    Project {
        key: String,
    },
}

/// When a row's field is left off the wire.
#[derive(Deserialize)]
#[serde(untagged)]
enum Policy {
    /// `keep`, `null`, `empty-array` or `derived`.
    Named(String),
    Default {
        default: Literal,
    },
}

type Policies = IndexMap<String, Policy>;

#[derive(Deserialize)]
pub(crate) struct CompactShell {
    at: ByKind<Option<Target>>,
    thread: Policies,
    project: Policies,
}

const PROJECT_INTERN_KEYS: [&str; 2] = ["id", "workspaceRoot"];
const THREAD_INTERN_KEYS: [&str; 8] = [
    "id",
    "projectId",
    "providerInstanceId",
    "branch",
    "worktreePath",
    "activeProviderThreadId",
    "latestRunId",
    "activeRunId",
];
const LINEAGE_NULL_KEYS: [&str; 2] = ["parentThreadId", "relationshipToParent"];
const ROWS: [&str; 3] = ["projects", "threads", "archivedThreads"];

fn omitted(policies: &Policies, key: &str, value: &Value) -> bool {
    match policies.get(key) {
        Some(Policy::Named(name)) => match name.as_str() {
            "null" => *value == Value::Null,
            "empty-array" => value.as_array().is_some_and(<[_]>::is_empty),
            _ => false,
        },
        Some(Policy::Default { default }) => *value == default.0,
        None => false,
    }
}

fn expand_by_defaults(row: &mut Map, policies: &Policies) {
    for (key, policy) in policies {
        if matches!(policy, Policy::Named(name) if name == "null") {
            row.entry(key.clone()).or_insert(Value::Null);
        }
    }
    for (key, policy) in policies {
        if let Policy::Default { default } = policy {
            row.entry(key.clone()).or_insert_with(|| default.0.clone());
        }
    }
    for (key, policy) in policies {
        if matches!(policy, Policy::Named(name) if name == "empty-array") {
            row.entry(key.clone())
                .or_insert_with(|| Value::Array(Vec::new()));
        }
    }
}

fn field<'a>(row: &'a Map, key: &str) -> &'a Value {
    static UNDEFINED: Value = Value::Undefined;
    row.get(key).unwrap_or(&UNDEFINED)
}

/// When a thread row was last changed, if nothing says otherwise.
fn updated_at_baseline(row: &Map) -> Option<&str> {
    field(row, "settledAt")
        .as_str()
        .or_else(|| field(row, "createdAt").as_str())
}

impl CompactShell {
    fn compact_thread(&self, row: &Map) -> Map {
        let item_count = match field(row, "itemCount") {
            Value::Number(count) => *count,
            _ => 0.0,
        };
        let instance = field(row, "modelSelection").get("instanceId");
        let omit_instance =
            matches!(instance, Value::String(_)) && field(row, "providerInstanceId") == instance;
        let omit_visible = *field(row, "visibleItemCount") == Value::Number(item_count);
        let omit_updated = updated_at_baseline(row)
            .is_some_and(|baseline| field(row, "updatedAt").as_str() == Some(baseline));

        let mut out = Map::new();
        for (key, value) in row {
            let skip = omitted(&self.thread, key, value)
                || (key == "providerInstanceId" && omit_instance)
                || (key == "visibleItemCount" && omit_visible)
                || (key == "updatedAt" && omit_updated);
            if skip {
                continue;
            }
            if let (true, Value::Object(lineage)) = (key == "lineage", value) {
                let kept: Map = lineage
                    .iter()
                    .filter(|(name, value)| {
                        let default = !value.is_defined()
                            || (**value == Value::Null
                                && LINEAGE_NULL_KEYS.contains(&name.as_str()))
                            || (*name == "rootThreadId" && *value == field(row, "id"));
                        !default
                    })
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                if !kept.is_empty() {
                    out.insert(key.clone(), Value::Object(kept));
                }
                continue;
            }
            out.insert(key.clone(), value.clone());
        }
        out
    }

    fn expand_thread(&self, row: &mut Map) {
        expand_by_defaults(row, &self.thread);
        if !row.contains_key("providerInstanceId") {
            let instance = field(row, "modelSelection").get("instanceId");
            if let Value::String(_) = instance {
                let instance = instance.clone();
                row.insert("providerInstanceId".to_owned(), instance);
            }
        }
        if !row.contains_key("visibleItemCount")
            && let Value::Number(count) = field(row, "itemCount")
        {
            let count = Value::Number(*count);
            row.insert("visibleItemCount".to_owned(), count);
        }
        if !row.contains_key("updatedAt")
            && let Some(baseline) = updated_at_baseline(row).map(Value::text)
        {
            row.insert("updatedAt".to_owned(), baseline);
        }
        let id = field(row, "id").as_str().map(Value::text);
        match row.get_mut("lineage") {
            None => {
                if let Some(id) = id {
                    let lineage = [
                        ("parentThreadId".to_owned(), Value::Null),
                        ("relationshipToParent".to_owned(), Value::Null),
                        ("rootThreadId".to_owned(), id),
                    ];
                    row.insert(
                        "lineage".to_owned(),
                        Value::Object(lineage.into_iter().collect()),
                    );
                }
            }
            Some(Value::Object(lineage)) => {
                for key in LINEAGE_NULL_KEYS {
                    lineage.entry(key.to_owned()).or_insert(Value::Null);
                }
                if let Some(id) = id {
                    lineage.entry("rootThreadId".to_owned()).or_insert(id);
                }
            }
            Some(_) => {}
        }
    }

    fn compact_project(&self, row: &Map) -> Map {
        let omit_updated = field(row, "createdAt")
            .as_str()
            .is_some_and(|created| field(row, "updatedAt").as_str() == Some(created));
        row.iter()
            .filter(|(key, value)| {
                !omitted(&self.project, key, value) && !(*key == "updatedAt" && omit_updated)
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }

    fn expand_project(&self, row: &mut Map) {
        expand_by_defaults(row, &self.project);
        if !row.contains_key("updatedAt")
            && let Some(created) = field(row, "createdAt").as_str().map(Value::text)
        {
            row.insert("updatedAt".to_owned(), created);
        }
    }

    fn compact_container(&self, container: &mut Map, empty_arrays: &[String]) {
        for key in ROWS {
            if let Some(Value::Array(rows)) = container.get_mut(key) {
                for row in rows {
                    if let Value::Object(fields) = row {
                        *fields = if key == "projects" {
                            self.compact_project(fields)
                        } else {
                            self.compact_thread(fields)
                        };
                    }
                }
            }
        }
        for key in empty_arrays {
            if field(container, key)
                .as_array()
                .is_some_and(<[_]>::is_empty)
            {
                container.shift_remove(key);
            }
        }
    }

    fn expand_container(&self, container: &mut Map, empty_arrays: &[String]) {
        for key in empty_arrays {
            container
                .entry(key.clone())
                .or_insert_with(|| Value::Array(Vec::new()));
        }
        for key in ROWS {
            if let Some(Value::Array(rows)) = container.get_mut(key) {
                for row in rows {
                    if let Value::Object(fields) = row {
                        if key == "projects" {
                            self.expand_project(fields);
                        } else {
                            self.expand_thread(fields);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn expand(&self, value: Value) -> Value {
        let Value::Object(mut raw) = value else {
            return value;
        };
        let ids = has_ids(&raw);
        let compact = is_true(&raw, "compactShell");
        if !ids && !compact {
            return Value::Object(raw);
        }
        let target = self.at.of(&raw).as_ref();
        if ids {
            let ids = take_ids(&mut raw);
            if let Some(Target::Snapshot { key, .. }) = target
                && let Some(container) = at(&mut raw, key.as_deref())
            {
                expand_strings(container, &ids);
            }
        }
        if compact {
            raw.shift_remove("compactShell");
            match target {
                Some(Target::Snapshot { key, empty_arrays }) => {
                    if let Some(container) = at(&mut raw, key.as_deref()) {
                        self.expand_container(container, empty_arrays);
                    }
                }
                Some(Target::Thread { key }) => {
                    if let Some(row) = at(&mut raw, Some(key)) {
                        self.expand_thread(row);
                    }
                }
                Some(Target::Project { key }) => {
                    if let Some(row) = at(&mut raw, Some(key)) {
                        self.expand_project(row);
                    }
                }
                None => {}
            }
        }
        Value::Object(raw)
    }

    pub(crate) fn compact(&self, value: Value) -> Value {
        let Value::Object(mut out) = value else {
            return value;
        };
        let compact = is_true(&out, "compactShell");
        let ids = is_true(&out, "idTable");
        if !compact && !ids {
            return Value::Object(out);
        }
        out.shift_remove("compactShell");
        out.shift_remove("idTable");
        let Some(target) = self.at.of(&out).as_ref() else {
            return Value::Object(out);
        };
        if compact {
            match target {
                Target::Snapshot { key, empty_arrays } => {
                    if let Some(container) = at(&mut out, key.as_deref()) {
                        self.compact_container(container, empty_arrays);
                    }
                }
                Target::Thread { key } => {
                    if let Some(row) = at(&mut out, Some(key)) {
                        *row = self.compact_thread(row);
                    }
                }
                Target::Project { key } => {
                    if let Some(row) = at(&mut out, Some(key)) {
                        *row = self.compact_project(row);
                    }
                }
            }
            out.insert("compactShell".to_owned(), Value::Bool(true));
        }
        if ids
            && let Target::Snapshot { key, .. } = target
            && let Some(container) = at(&mut out, key.as_deref())
        {
            let table = intern_strings(container);
            if !table.is_empty() {
                out.insert("ids".to_owned(), Value::Array(table));
            }
        }
        Value::Object(out)
    }
}

/// Visits every place of a snapshot where a string may be interned.
fn each_string(container: &mut Map, f: &mut impl FnMut(&mut Value)) {
    fn visit(map: &mut Map, keys: &[&str], f: &mut impl FnMut(&mut Value)) {
        for key in keys {
            if let Some(value) = map.get_mut(*key) {
                f(value);
            }
        }
    }
    let selection = ["instanceId", "model"];
    if let Some(Value::Array(projects)) = container.get_mut("projects") {
        for project in projects {
            if let Value::Object(project) = project {
                visit(project, &PROJECT_INTERN_KEYS, f);
                if let Some(Value::Object(chosen)) = project.get_mut("defaultModelSelection") {
                    visit(chosen, &selection, f);
                }
            }
        }
    }
    for key in ["threads", "archivedThreads"] {
        if let Some(Value::Array(threads)) = container.get_mut(key) {
            for thread in threads {
                let Value::Object(thread) = thread else {
                    continue;
                };
                visit(thread, &THREAD_INTERN_KEYS, f);
                if let Some(Value::Object(chosen)) = thread.get_mut("modelSelection") {
                    visit(chosen, &selection, f);
                }
                if let Some(Value::Object(lineage)) = thread.get_mut("lineage") {
                    visit(lineage, &["parentThreadId", "rootThreadId"], f);
                }
                if let Some(Value::Array(history)) = thread.get_mut("providerInstanceHistory") {
                    history.iter_mut().for_each(&mut *f);
                }
            }
        }
    }
    let counts = |entries: Option<&mut Value>, f: &mut dyn FnMut(&mut Value)| {
        if let Some(Value::Array(entries)) = entries {
            for entry in entries {
                if let Value::Object(entry) = entry
                    && let Some(project) = entry.get_mut("projectId")
                {
                    f(project);
                }
            }
        }
    };
    if let Some(Value::Object(older)) = container.get_mut("olderSettled") {
        counts(older.get_mut("counts"), f);
    }
    counts(container.get_mut("counts"), f);
}

/// Replaces the strings used twice or more with their place in the table.
fn intern_strings(container: &mut Map) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut repeated = HashSet::new();
    each_string(container, &mut |value| {
        if let Value::String(text) = value
            && js::length(text) >= 2
            && !seen.insert(text.clone())
        {
            repeated.insert(text.clone());
        }
    });
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut ids = Vec::new();
    each_string(container, &mut |value| {
        if let Value::String(text) = value
            && repeated.contains(text)
        {
            let next = ids.len();
            let position = *index.entry(text.clone()).or_insert(next);
            if position == next {
                ids.push(value.clone());
            }
            *value = Value::Number(position as f64);
        }
    });
    ids
}

fn expand_strings(container: &mut Map, ids: &[Value]) {
    each_string(container, &mut |value| {
        if let Value::Number(index) = value
            && let found @ Value::String(_) = lookup(ids, *index)
        {
            *value = found;
        }
    });
}
