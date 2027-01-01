//! What one subscriber holds, and so how each change is written to it
//! (`ShellStream.ts` `guardShellChains`, `skipUnchangedThreadShells`,
//! `applyShellStreamWireOptions`, `diffThreadShell`).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::object;
use crate::shell::{Lineage, Shell, is_live_subagent};
use crate::wire::Form;

/// A row that changed less than this long ago and says nothing new is not
/// sent again.
const RESEND_MS: i64 = 5_000;
const MAX_PATCH_FIELDS: usize = 12;
const MAX_TRACKED: usize = 2_048;

/// One change of the shell, before it takes the client's form.
pub(crate) enum Item {
    Snapshot(Map<String, Value>),
    /// The projects of `roots` alone, as their repositories were looked up.
    Identities {
        snapshot: Map<String, Value>,
        roots: Vec<String>,
    },
    Synchronized {
        through: Option<i64>,
        /// The run of the server, for a client that does not have its name.
        run: Option<String>,
    },
    SnapshotRequired,
    ProjectUpdated {
        sequence: i64,
        project: Value,
    },
    ProjectRemoved {
        sequence: i64,
        project_id: String,
    },
    ThreadUpdated {
        sequence: i64,
        shell: Shell,
        /// A client waits for this to drop its own guess of the change.
        acknowledges: bool,
    },
    ThreadRemoved {
        sequence: i64,
        thread_id: String,
    },
}

impl Item {
    fn sequence(&self) -> Option<i64> {
        match self {
            Self::Snapshot(_)
            | Self::Identities { .. }
            | Self::Synchronized { .. }
            | Self::SnapshotRequired => None,
            Self::ProjectUpdated { sequence, .. }
            | Self::ProjectRemoved { sequence, .. }
            | Self::ThreadUpdated { sequence, .. }
            | Self::ThreadRemoved { sequence, .. } => Some(*sequence),
        }
    }
}

/// The rows the client was last sent, the oldest dropped first. A row is kept
/// as its JSON, a fraction of the size of the object, and read back only when
/// its thread changes.
#[derive(Default)]
struct Sent {
    rows: HashMap<String, (Box<[u8]>, i64, u64)>,
    order: BTreeMap<u64, String>,
    next: u64,
}

impl Sent {
    fn clear(&mut self) {
        self.rows.clear();
        self.order.clear();
    }

    fn remove(&mut self, id: &str) {
        if let Some((_, _, at)) = self.rows.remove(id) {
            self.order.remove(&at);
        }
    }

    fn remember(&mut self, row: &Map<String, Value>, now: i64) {
        let id = row.get("id").and_then(Value::as_str).unwrap_or_default();
        self.remove(id);
        // A row that cannot be written is sent whole next time.
        let Ok(mut json) = talia_json::to_vec(row) else {
            return;
        };
        json.shrink_to_fit();
        let id = id.to_owned();
        self.next += 1;
        self.order.insert(self.next, id.clone());
        self.rows
            .insert(id, (json.into_boxed_slice(), now, self.next));
        if self.rows.len() > MAX_TRACKED
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.rows.remove(&oldest);
        }
    }

    fn get(&self, id: &str) -> Option<(Map<String, Value>, i64)> {
        let (json, at, _) = self.rows.get(id)?;
        let row = serde_json::from_slice(json).ok()?;
        Some((row, *at))
    }
}

/// Which rows a client of a trimmed snapshot holds, so that a child that wakes
/// is not sent before the threads above it.
#[derive(Default)]
struct Held {
    /// Each row with where the walk up from it goes next.
    rows: HashMap<String, Option<String>>,
    /// Whether these are all the rows the client holds, as after a snapshot.
    complete: bool,
    /// Ancestors the latest snapshot did not have either.
    absent: HashSet<String>,
}

fn next_in_walk(row: &Map<String, Value>) -> Option<String> {
    let lineage = Lineage::of(row.get("lineage"));
    match lineage.is_listed() {
        true => None,
        false => lineage.parent.map(str::to_owned),
    }
}

/// A live child's walk must reach its listed ancestor to show there what it
/// is doing.
fn needs_chain(row: &Map<String, Value>) -> bool {
    !Lineage::of(row.get("lineage")).is_listed() && is_live_subagent(row)
}

impl Held {
    fn missing_ancestor(&self, mut next: Option<String>) -> Option<String> {
        let mut seen = HashSet::new();
        while let Some(id) = next {
            if !seen.insert(id.clone()) {
                break;
            }
            match self.rows.get(&id) {
                Some(after) => next = after.clone(),
                None => return Some(id),
            }
        }
        None
    }

    fn hold(&mut self, snapshot: &Map<String, Value>) {
        let threads = snapshot.get("threads").and_then(Value::as_array);
        let threads = threads.map_or(&[][..], Vec::as_slice);
        let threads = threads.iter().filter_map(Value::as_object);
        self.rows = threads
            .clone()
            .filter_map(|row| Some((row.get("id")?.as_str()?.to_owned(), next_in_walk(row))))
            .collect();
        self.complete = true;
        self.absent = threads
            .filter(|row| needs_chain(row))
            .filter_map(|row| self.missing_ancestor(next_in_walk(row)))
            .collect();
    }
}

/// `shellValuesEqual`. A number read back from the JSON that was sent may be
/// held as an integer where the row has a double.
fn equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => left.as_f64() == right.as_f64(),
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(l, r)| equal(l, r))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, l)| right.get(key).is_some_and(|r| equal(l, r)))
        }
        _ => left == right,
    }
}

/// `diffThreadShell`: the keys that changed, or `None` if the whole row has to
/// be sent.
fn diff(previous: &Map<String, Value>, next: &Shell) -> Option<Map<String, Value>> {
    let gone = previous.keys().any(|key| !next.0.contains_key(key));
    if gone {
        return None;
    }
    let mut patch = Map::new();
    for (key, value) in &next.0 {
        if key != "id" && !previous.get(key).is_some_and(|before| equal(before, value)) {
            if patch.len() == MAX_PATCH_FIELDS {
                return None;
            }
            patch.insert(key.clone(), value.clone());
        }
    }
    Some(patch)
}

fn same_but_updated_at(left: &Shell, right: &Map<String, Value>) -> bool {
    let count = |row: &Map<String, Value>| row.keys().filter(|key| *key != "updatedAt").count();
    count(&left.0) == count(right)
        && left.0.iter().all(|(key, value)| {
            key == "updatedAt" || right.get(key).is_some_and(|other| equal(value, other))
        })
}

/// One subscriber.
pub(crate) struct View {
    form: Form,
    /// The client takes patches and cursors.
    deltas: bool,
    /// The client asked for a trimmed snapshot.
    trimmed: bool,
    sent: Sent,
    held: Held,
    /// Items up to here are already in the latest snapshot.
    covered: i64,
    /// The sequence the client is at: it ignores what is not newer.
    newest: i64,
    /// The projects of each root as last sent for their identity
    /// (`dedupeShellEnrichment`).
    identified: HashMap<String, Vec<Value>>,
}

impl View {
    pub(crate) fn new(form: Form, deltas: bool, trimmed: bool) -> Self {
        Self {
            form,
            deltas,
            trimmed,
            sent: Sent::default(),
            held: Held::default(),
            covered: 0,
            newest: 0,
            identified: HashMap::new(),
        }
    }

    /// Whether `item` cannot go out before a fresh snapshot: the client would
    /// ignore it, as the projects' feed or the threads' was behind the other; or
    /// it is a live child whose ancestors the client does not hold.
    pub(crate) fn needs_snapshot(&self, item: &Item) -> bool {
        if self.covers(item) {
            return false;
        }
        // Two items never share a sequence, so an equal one was sent already.
        if item.sequence().is_some_and(|it| it < self.newest) {
            return true;
        }
        let Item::ThreadUpdated { shell, .. } = item else {
            return false;
        };
        if !self.trimmed || !needs_chain(&shell.0) {
            return false;
        }
        let row = shell.lineage();
        self.held
            .missing_ancestor(row.parent.map(str::to_owned))
            .is_some_and(|missing| {
                !self.held.absent.contains(&missing) && (self.held.complete || missing != row.root)
            })
    }

    fn covers(&self, item: &Item) -> bool {
        item.sequence().is_some_and(|it| it <= self.covered)
    }

    /// The wire object for `item`, if the client has to hear of it.
    pub(crate) fn write(&mut self, item: Item, now: i64) -> Option<Value> {
        if self.covers(&item) {
            return None;
        }
        let sequence = match &item {
            Item::Snapshot(snapshot) => {
                let sequence = snapshot.get("snapshotSequence").and_then(Value::as_i64);
                self.covered = sequence.unwrap_or(0);
                sequence
            }
            Item::Synchronized { through, .. } => *through,
            other => other.sequence(),
        };
        let written = self.shape(item, now)?;
        self.newest = self.newest.max(sequence.unwrap_or(0));
        Some(written)
    }

    fn shape(&mut self, item: Item, now: i64) -> Option<Value> {
        let form = self.form;
        if matches!(
            item,
            Item::Snapshot(_) | Item::ProjectUpdated { .. } | Item::ProjectRemoved { .. }
        ) {
            self.identified.clear();
        }
        let value = match item {
            Item::Snapshot(snapshot) => {
                if self.trimmed {
                    self.held.hold(&snapshot);
                }
                self.sent.clear();
                if self.deltas {
                    let threads = snapshot.get("threads").and_then(Value::as_array);
                    let threads = threads.map_or(&[][..], Vec::as_slice);
                    // Only the last rows stay tracked.
                    let dropped = threads.len().saturating_sub(MAX_TRACKED);
                    for row in threads[dropped..].iter().filter_map(Value::as_object) {
                        self.sent.remember(row, now);
                    }
                }
                form.item(object([
                    ("kind", "snapshot".into()),
                    ("snapshot", snapshot.into()),
                ]))
            }
            Item::Identities { snapshot, roots } => return self.identities(snapshot, roots),
            Item::Synchronized { through, run } => {
                let mut item = object([("kind", "synchronized".into())]);
                if let Some(through) = through {
                    item.insert("throughSequence".to_owned(), through.into());
                }
                if let Some(run) = run {
                    item.insert("eventLogId".to_owned(), run.into());
                }
                Value::Object(item)
            }
            Item::SnapshotRequired => json!({ "kind": "snapshot-required" }),
            Item::ProjectUpdated { sequence, project } => form.item(object([
                ("kind", "project.updated".into()),
                ("sequence", sequence.into()),
                ("project", project),
            ])),
            Item::ProjectRemoved {
                sequence,
                project_id,
            } => json!({
                "kind": "project.removed",
                "sequence": sequence,
                "projectId": project_id,
            }),
            Item::ThreadRemoved {
                sequence,
                thread_id,
            } => {
                self.held.rows.remove(&thread_id);
                self.sent.remove(&thread_id);
                json!({
                    "kind": "thread.removed",
                    "sequence": sequence,
                    "location": "active",
                    "threadId": thread_id,
                })
            }
            Item::ThreadUpdated {
                sequence,
                shell,
                acknowledges,
            } => return self.thread_updated(sequence, shell, acknowledges, now),
        };
        Some(value)
    }

    /// A frame that tells each root nothing new is not sent. Frames split by
    /// size and time, so each root is compared by itself.
    fn identities(&mut self, snapshot: Map<String, Value>, roots: Vec<String>) -> Option<Value> {
        let projects = snapshot.get("projects").and_then(Value::as_array);
        let of = |root: &String| -> Vec<Value> {
            projects
                .into_iter()
                .flatten()
                .filter(|project| project["workspaceRoot"] == root.as_str())
                .cloned()
                .collect()
        };
        let now: Vec<(String, Vec<Value>)> =
            roots.iter().map(|root| (root.clone(), of(root))).collect();
        if now
            .iter()
            .all(|(root, projects)| self.identified.get(root) == Some(projects))
        {
            return None;
        }
        self.identified.extend(now);
        Some(self.form.item(object([
            ("kind", "snapshot".into()),
            ("snapshot", snapshot.into()),
            ("resolvedRepositoryIdentityRoots", roots.into()),
        ])))
    }

    fn thread_updated(
        &mut self,
        sequence: i64,
        shell: Shell,
        acknowledges: bool,
        now: i64,
    ) -> Option<Value> {
        if self.trimmed {
            let walk = next_in_walk(&shell.0);
            self.held.rows.insert(shell.id().to_owned(), walk);
        }
        if let Some((previous, at)) = self.sent.get(shell.id()) {
            let recent = !acknowledges && now - at < RESEND_MS;
            if !self.deltas {
                if recent && same_but_updated_at(&shell, &previous) {
                    return None;
                }
            } else if let Some(patch) = diff(&previous, &shell) {
                if recent && patch.keys().all(|key| key == "updatedAt") {
                    return None;
                }
                let id = shell.id().to_owned();
                self.sent.remember(&shell.0, now);
                return Some(match patch.is_empty() {
                    true => json!({ "kind": "cursor", "sequence": sequence }),
                    false => json!({
                        "kind": "thread.patched",
                        "sequence": sequence,
                        "location": "active",
                        "threadId": id,
                        "patch": patch,
                    }),
                });
            }
        }
        self.sent.remember(&shell.0, now);
        Some(self.form.item(object([
            ("kind", "thread.updated".into()),
            ("sequence", sequence.into()),
            ("location", "active".into()),
            ("thread", shell.into_value()),
        ])))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn row(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(row) => row,
            _ => Map::new(),
        }
    }

    #[test]
    fn a_row_read_back_is_the_row_that_was_sent() {
        // `2.0` is written `2`, as JavaScript writes it, and read back an integer.
        let sent = row(json!({
            "id": "thread:1",
            "modelSelection": { "options": [{ "value": 2.0 }] },
            "title": "One",
        }));
        let mut tracked = Sent::default();
        tracked.remember(&sent, 7);
        let Some((previous, at)) = tracked.get("thread:1") else {
            panic!("the row is not tracked");
        };
        assert_eq!(at, 7);
        assert_eq!(diff(&previous, &Shell(sent.clone())), Some(Map::new()));
        assert!(same_but_updated_at(&Shell(sent), &previous));
    }
}
