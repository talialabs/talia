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
use crate::wire::{Lineage, ThreadItem};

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
    lineage: Lineage,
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
    parent: Option<String>,
    snapshot: Option<Arc<RawValue>>,
    /// In the order in which each was first heard of, which is the order new things are listed in.
    slots: Vec<Slot>,
    places: HashMap<(&'static str, String), usize>,
    /// Something changed since the last write.
    unwritten: bool,
    pace: Pace,
}

impl Record {
    pub(super) fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            parent: None,
            snapshot: None,
            slots: Vec::new(),
            places: HashMap::new(),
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

    pub(super) fn hear(&mut self, raw: &RawValue) {
        let Ok(item) = serde_json::from_str::<Envelope>(raw.get()) else {
            return;
        };
        let raw: Arc<RawValue> = raw.to_owned().into();
        match item.kind.as_str() {
            "snapshot" => {
                // The item is `{"kind": "snapshot", …the snapshot's fields}`.
                if item.snapshot_sequence.is_none() {
                    return;
                }
                let lineage = item.projection.and_then(|it| Some(it.thread?.lineage));
                self.parent = lineage
                    .filter(|it| it.relationship_to_parent.as_deref() == Some("subagent"))
                    .and_then(|it| it.parent_thread_id);
                self.snapshot = Some(raw);
                self.slots.clear();
                self.places.clear();
            }
            "event" => {
                let Some((family, id)) = item.event.as_ref().and_then(about) else {
                    return;
                };
                let slot = self.slot(family, id);
                slot.event = Some(raw);
                slot.deltas.clear();
            }
            "text-delta" => {
                let of = match item.target.as_deref() {
                    Some("turn-item") => item.id,
                    _ => item.mirror_item_id,
                };
                if let Some(of) = of {
                    self.slot("item", &of).deltas.push(raw);
                }
            }
            _ => {}
        }
    }

    pub(super) fn changed(&mut self, settled: bool, now: Instant) {
        // Leaving the thread writes it, settled or not.
        self.unwritten = true;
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
            parent: self.parent.clone(),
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
    let text = std::fs::read(place.thread(id)?).ok()?;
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
    fold.forget_place();
    Some(fold)
}
