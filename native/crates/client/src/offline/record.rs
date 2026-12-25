//! A thread as the server sent it: its snapshot, and of the events after it the newest about each
//! thing. Read again by the fold that reads the server.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::value::RawValue;
use tokio::time::Instant;

use super::disk::{Job, Place, VERSION};
use super::{Pace, THREAD_EVERY};
use crate::thread::ThreadFold;
use crate::wire::ThreadItem;

/// A thread that is larger is not kept, and the older copy of it goes, as in the web app
/// (`THREAD_CACHE_MAX_JSON_LENGTH`): one followed live keeps every item it streams.
pub(super) const LIMIT: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    kind: String,
    event: Option<EventEnvelope>,
    snapshot_sequence: Option<i64>,
    projection: Option<Projection>,
    /// Of a text delta.
    id: Option<String>,
    target: Option<String>,
    mirror_item_id: Option<String>,
}

#[derive(Deserialize)]
struct EventEnvelope {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    payload: Payload,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Payload {
    id: Option<String>,
    provider_session_id: Option<String>,
}

#[derive(Deserialize)]
struct Projection {
    #[serde(default)]
    thread: Option<ProjectionThread>,
}

#[derive(Deserialize)]
struct ProjectionThread {
    #[serde(default)]
    lineage: Family,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Family {
    parent_thread_id: Option<String>,
    root_thread_id: Option<String>,
    relationship_to_parent: Option<String>,
}

impl Family {
    /// The listed threads that a thread belongs to that lists leave out: a subagent's parent may
    /// be a subagent itself, and then the root is listed.
    fn listed_for(self) -> Vec<String> {
        if self.relationship_to_parent.as_deref() != Some("subagent") {
            return Vec::new();
        }
        let mut of: Vec<String> = [self.parent_thread_id, self.root_thread_id]
            .into_iter()
            .flatten()
            .collect();
        of.dedup();
        of
    }
}

/// What an event is about: a later one about the same replaces it. None for events that nothing
/// reads.
fn about(event: &EventEnvelope) -> Option<(&'static str, &str)> {
    let family = match event.kind.as_str() {
        "turn-item.updated" => "item",
        "runtime-request.updated" => "request",
        "run.created" | "run.updated" => "run",
        "message.updated" => "message",
        "provider-thread.updated" => "agent",
        "provider-session.attached" | "provider-session.updated" => "session",
        "provider-session.detached" => {
            return Some(("session", event.payload.provider_session_id.as_deref()?));
        }
        "provider-turn.updated" => "turn",
        "checkpoint.captured" => "checkpoint",
        "run-attempt.created" | "run-attempt.updated" => "attempt",
        // Which steps stand under one line.
        "node.updated" => "node",
        _ => return None,
    };
    Some((family, event.payload.id.as_deref()?))
}

#[derive(Default)]
struct Slot {
    event: Option<Arc<RawValue>>,
    /// Text that came after the event.
    deltas: Vec<Arc<RawValue>>,
}

pub(super) struct Record {
    id: String,
    /// Of a thread that the list leaves out: a subagent's.
    of: Vec<String>,
    snapshot: Option<Arc<RawValue>>,
    /// In the order in which each was first heard of, which is the order new things are listed in.
    slots: Vec<Slot>,
    places: HashMap<(&'static str, String), usize>,
    /// Of the snapshot and the events that are held.
    bytes: usize,
    /// A turn ran when it last changed.
    running: bool,
    /// The list said that the thread is gone: it may only be archived, and come back.
    pub(super) gone: bool,
    /// Something changed since the last write.
    unwritten: bool,
    pace: Pace,
}

impl Record {
    pub(super) fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            of: Vec::new(),
            snapshot: None,
            slots: Vec::new(),
            places: HashMap::new(),
            bytes: 0,
            running: false,
            gone: false,
            unwritten: false,
            pace: Pace::new(THREAD_EVERY),
        }
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    fn slot(&mut self, family: &'static str, id: &str) -> &mut Slot {
        let next = self.slots.len();
        let place = *self.places.entry((family, id.to_owned())).or_insert(next);
        if place == next {
            self.slots.push(Slot::default());
        }
        &mut self.slots[place]
    }

    fn drop_held(&mut self) {
        self.snapshot = None;
        self.slots.clear();
        self.places.clear();
        self.bytes = 0;
    }

    /// Takes an item of the stream. True when what is held has grown too large with it: nothing of
    /// it is kept until another snapshot comes.
    pub(super) fn hear(&mut self, raw: &RawValue) -> bool {
        let Ok(item) = serde_json::from_str::<Envelope>(raw.get()) else {
            return false;
        };
        let raw: Arc<RawValue> = raw.to_owned().into();
        match item.kind.as_str() {
            "snapshot" => {
                // The item is `{"kind": "snapshot", …the snapshot's fields}`.
                if item.snapshot_sequence.is_none() {
                    return false;
                }
                let lineage = item.projection.and_then(|it| Some(it.thread?.lineage));
                self.of = lineage.map_or_else(Vec::new, Family::listed_for);
                self.drop_held();
                self.gone = false;
                self.bytes = raw.get().len();
                self.snapshot = Some(raw);
            }
            // Without a snapshot before them there is nothing to add to.
            _ if self.snapshot.is_none() => return false,
            "event" => {
                let Some((family, id)) = item.event.as_ref().and_then(about) else {
                    return false;
                };
                let size = raw.get().len();
                let slot = self.slot(family, id);
                let old = slot.event.replace(raw);
                let old = old.iter().chain(&slot.deltas);
                let freed: usize = old.map(|it| it.get().len()).sum();
                slot.deltas.clear();
                self.bytes = self.bytes + size - freed;
            }
            "text-delta" => {
                let of = match item.target.as_deref() {
                    Some("turn-item") => item.id,
                    _ => item.mirror_item_id,
                };
                if let Some(of) = of {
                    self.bytes += raw.get().len();
                    self.slot("item", &of).deltas.push(raw);
                }
            }
            _ => {}
        }
        let over = self.bytes > LIMIT;
        if over {
            self.drop_held();
        }
        over
    }

    pub(super) fn changed(&mut self, settled: bool, now: Instant) {
        // Leaving the thread writes it, settled or not.
        self.unwritten = true;
        // The end of a turn is written soon, however lately it was written before: the app may be
        // closed next, and the server away when it is started again.
        if settled && self.running {
            self.pace.last = None;
        }
        self.running = !settled;
        if settled {
            self.pace.changed(now);
        } else {
            // A turn runs: the write waits for its end.
            self.pace.since = None;
        }
    }

    pub(super) fn due(&self) -> Option<Instant> {
        self.pace.due()
    }

    /// What there is to write, if it is not written yet.
    pub(super) fn take(&mut self) -> Option<Job> {
        if !std::mem::take(&mut self.unwritten) {
            return None;
        }
        self.pace.take(Instant::now());
        let after = { self.slots.iter() }.flat_map(|slot| slot.event.iter().chain(&slot.deltas));
        self.snapshot.is_some().then(|| Job::Thread {
            id: self.id.clone(),
            of: self.of.clone(),
            items: { self.snapshot.iter().chain(after) }.cloned().collect(),
        })
    }
}

/// The kept thread, folded. None when there is none or it cannot be read.
pub(super) fn read(place: &Place, id: &str) -> Option<ThreadFold> {
    #[derive(Deserialize)]
    struct File {
        version: u32,
        thread: String,
        items: Vec<Box<RawValue>>,
    }
    let path = place.thread(id)?;
    // With what stands around the items.
    let most = (LIMIT + LIMIT / 4) as u64;
    if std::fs::metadata(&path).ok()?.len() > most {
        return None;
    }
    let text = std::fs::read(path).ok()?;
    let file: File = serde_json::from_slice(&text).ok()?;
    if file.version != VERSION || file.thread != id {
        return None;
    }
    let mut fold = ThreadFold::new(id);
    for raw in file.items {
        let mut item: ThreadItem = serde_json::from_str(raw.get()).ok()?;
        // What was left out between them leaves holes in the numbers, and what was first heard of
        // early can be newest: the file's order counts.
        let next = fold.sequence().map(|sequence| sequence + 1);
        match &mut item {
            ThreadItem::Event { sequence, .. } => *sequence = next?,
            ThreadItem::TextDelta(delta) => delta.sequence = next?,
            ThreadItem::Snapshot(_) => {}
            ThreadItem::Synchronized | ThreadItem::Other => return None,
        }
        fold.apply(item).ok()?;
    }
    fold.sequence()?;
    // Only to be shown: what follows the thread asks for all of it.
    fold.set_copied();
    Some(fold)
}
