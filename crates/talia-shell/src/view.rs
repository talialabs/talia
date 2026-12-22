//! What one subscriber holds, and so how each change is written to it
//! (`ShellStream.ts` `guardShellChains`, `skipUnchangedThreadShells`,
//! `applyShellStreamWireOptions`, `diffThreadShell`).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::shell::Shell;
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
    Synchronized(Option<i64>),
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
            | Self::Synchronized(_)
            | Self::SnapshotRequired => None,
            Self::ProjectUpdated { sequence, .. }
            | Self::ProjectRemoved { sequence, .. }
            | Self::ThreadUpdated { sequence, .. }
            | Self::ThreadRemoved { sequence, .. } => Some(*sequence),
        }
    }
}

/// The rows the client was last sent, the oldest dropped first.
#[derive(Default)]
struct Sent {
    rows: HashMap<String, (Shell, i64, u64)>,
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

    fn remember(&mut self, shell: Shell, now: i64) {
        let id = shell.id().to_owned();
        self.remove(&id);
        self.next += 1;
        self.order.insert(self.next, id.clone());
        self.rows.insert(id, (shell, now, self.next));
        if self.rows.len() > MAX_TRACKED
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.rows.remove(&oldest);
        }
    }

    fn get(&self, id: &str) -> Option<(&Shell, i64)> {
        self.rows.get(id).map(|(shell, at, _)| (shell, *at))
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
    /// Items up to here are already in the latest snapshot.
    covered: Option<i64>,
    /// Ancestors the latest snapshot did not have either.
    absent: HashSet<String>,
}

fn next_in_walk(row: &Value) -> Option<String> {
    let lineage = crate::shell::Lineage::of(row.get("lineage"));
    match lineage.is_listed() {
        true => None,
        false => lineage.parent.map(str::to_owned),
    }
}

/// A live child's walk must reach its listed ancestor to show there what it
/// is doing.
fn needs_chain(shell: &Shell) -> bool {
    !shell.lineage().is_listed() && shell.is_live_subagent()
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
        self.rows = threads
            .iter()
            .filter_map(|row| Some((row.get("id")?.as_str()?.to_owned(), next_in_walk(row))))
            .collect();
        self.complete = true;
        self.covered = snapshot.get("snapshotSequence").and_then(Value::as_i64);
        self.absent = threads
            .iter()
            .filter_map(|row| row.as_object())
            .map(|row| Shell(row.clone()))
            .filter(needs_chain)
            .filter_map(|shell| self.missing_ancestor(next_in_walk(&shell.to_value())))
            .collect();
    }
}

/// `diffThreadShell`: the keys that changed, or `None` if the whole row has to
/// be sent.
fn diff(previous: &Shell, next: &Shell) -> Option<Map<String, Value>> {
    let gone = previous.0.keys().any(|key| !next.0.contains_key(key));
    if gone {
        return None;
    }
    let mut patch = Map::new();
    for (key, value) in &next.0 {
        if key != "id" && previous.0.get(key) != Some(value) {
            if patch.len() == MAX_PATCH_FIELDS {
                return None;
            }
            patch.insert(key.clone(), value.clone());
        }
    }
    Some(patch)
}

fn same_but_updated_at(left: &Shell, right: &Shell) -> bool {
    let count = |shell: &Shell| shell.0.keys().filter(|key| *key != "updatedAt").count();
    count(left) == count(right)
        && left
            .0
            .iter()
            .all(|(key, value)| key == "updatedAt" || right.0.get(key) == Some(value))
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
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
            identified: HashMap::new(),
        }
    }

    /// Whether `item` cannot go out before a fresh snapshot: a live child
    /// whose ancestors the client does not hold.
    pub(crate) fn needs_snapshot(&self, item: &Item) -> bool {
        let Item::ThreadUpdated { shell, .. } = item else {
            return false;
        };
        if !self.trimmed || self.covers(item) || !needs_chain(shell) {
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
        self.trimmed
            && item
                .sequence()
                .zip(self.held.covered)
                .is_some_and(|(sequence, covered)| sequence <= covered)
    }

    /// The wire object for `item`, if the client has to hear of it.
    pub(crate) fn write(&mut self, item: Item, now: i64) -> Option<Value> {
        if self.covers(&item) {
            return None;
        }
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
                    for row in threads.into_iter().flatten().filter_map(Value::as_object) {
                        self.sent.remember(Shell(row.clone()), now);
                    }
                }
                form.item(object(json!({ "kind": "snapshot", "snapshot": snapshot })))
            }
            Item::Identities { snapshot, roots } => return self.identities(snapshot, roots),
            Item::Synchronized(through) => {
                let mut item = object(json!({ "kind": "synchronized" }));
                if let Some(through) = through {
                    item.insert("throughSequence".to_owned(), through.into());
                }
                Value::Object(item)
            }
            Item::SnapshotRequired => json!({ "kind": "snapshot-required" }),
            Item::ProjectUpdated { sequence, project } => form.item(object(json!({
                "kind": "project.updated",
                "sequence": sequence,
                "project": project,
            }))),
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
        Some(self.form.item(object(json!({
            "kind": "snapshot",
            "snapshot": snapshot,
            "resolvedRepositoryIdentityRoots": roots,
        }))))
    }

    fn thread_updated(
        &mut self,
        sequence: i64,
        shell: Shell,
        acknowledges: bool,
        now: i64,
    ) -> Option<Value> {
        if self.trimmed {
            let walk = next_in_walk(&shell.to_value());
            self.held.rows.insert(shell.id().to_owned(), walk);
        }
        if let Some((previous, at)) = self.sent.get(shell.id()) {
            let recent = !acknowledges && now - at < RESEND_MS;
            if !self.deltas {
                if recent && same_but_updated_at(&shell, previous) {
                    return None;
                }
            } else if let Some(patch) = diff(previous, &shell) {
                if recent && patch.keys().all(|key| key == "updatedAt") {
                    return None;
                }
                let id = shell.id().to_owned();
                self.sent.remember(shell, now);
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
        let row = shell.to_value();
        self.sent.remember(shell, now);
        Some(self.form.item(object(json!({
            "kind": "thread.updated",
            "sequence": sequence,
            "location": "active",
            "thread": row,
        }))))
    }
}
