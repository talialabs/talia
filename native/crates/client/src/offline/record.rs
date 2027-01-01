//! A thread as the server sent it: its snapshot, and everything that came after it. Read again by the
//! fold that reads the server, that is the thread as it was, and the server is asked only for what is
//! new since. Where that would grow too long, of the events the newest about each thing: enough to be
//! shown until the server has sent all of it.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::value::{RawValue, Value};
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
    event_log_id: Option<String>,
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
    /// Of a row.
    ordinal: Value,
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

impl Envelope {
    /// The row that a text delta belongs to.
    fn text_of(&self) -> Option<&String> {
        match self.target.as_deref()? {
            "turn-item" => self.id.as_ref(),
            _ => self.mirror_item_id.as_ref(),
        }
    }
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

/// What came after the snapshot, in its order. Only that is left out which a later event about the same
/// row makes worthless, as the server does in what it sends again (`ThreadLiveEventCoalescer.ts`).
#[derive(Default)]
struct Log {
    items: Vec<Option<Arc<RawValue>>>,
    bytes: usize,
    rows: HashMap<String, Row>,
}

/// The first event about a row stays: it says where the row stands.
struct Row {
    ordinal: Value,
    /// Where the later ones are, and the text after them.
    later: Vec<usize>,
}

impl Log {
    fn push(&mut self, raw: &Arc<RawValue>) -> usize {
        self.bytes += raw.get().len();
        self.items.push(Some(Arc::clone(raw)));
        self.items.len() - 1
    }

    fn hear(&mut self, item: &Envelope, raw: &Arc<RawValue>) {
        let place = self.push(raw);
        let event = { item.event.as_ref() }.filter(|event| event.kind == "turn-item.updated");
        if let Some((id, ordinal)) =
            event.and_then(|event| Some((event.payload.id.as_ref()?, &event.payload.ordinal)))
        {
            match self.rows.get_mut(id) {
                Some(row) if row.ordinal == *ordinal => {
                    for old in std::mem::replace(&mut row.later, vec![place]) {
                        let old = self.items[old].take();
                        self.bytes -= old.map_or(0, |old| old.get().len());
                    }
                }
                _ => {
                    let row = Row {
                        ordinal: ordinal.clone(),
                        later: Vec::new(),
                    };
                    self.rows.insert(id.clone(), row);
                }
            }
        } else if let Some(row) = item.text_of().and_then(|id| self.rows.get_mut(id)) {
            row.later.push(place);
        }
    }
}

pub(super) struct Record {
    id: String,
    /// Of a thread that the list leaves out: a subagent's.
    of: Vec<String>,
    snapshot: Option<Arc<RawValue>>,
    /// Nothing once it was too long: then the slots are what is kept.
    log: Option<Log>,
    /// Which server it is by now, and which sent the snapshot.
    server: Option<Arc<str>>,
    by: Option<Arc<str>>,
    /// The run of the server that the last of it is of ([`ThreadFold::log`]).
    run: Option<Arc<str>>,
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
            log: None,
            server: None,
            by: None,
            run: None,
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

    pub(super) fn reached(&mut self, server: Option<Arc<str>>) {
        self.server = server;
    }

    pub(super) fn is_of(&mut self, run: &str) {
        if self.run.as_deref() != Some(run) {
            self.run = Some(run.into());
            self.unwritten = true;
        }
    }

    /// Whether there is anything of it yet.
    pub(super) fn is_empty(&self) -> bool {
        self.snapshot.is_none()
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
        self.log = None;
        self.by = None;
        self.slots.clear();
        self.places.clear();
        self.bytes = 0;
    }

    /// Takes an item of the stream. True when what is held has grown too large with it: nothing of
    /// it is kept until another snapshot comes.
    pub(super) fn hear(&mut self, raw: &RawValue) -> bool {
        let Ok(item) = serde_json::from_str::<Envelope>(raw.get()) else {
            // It changed the thread all the same.
            self.log = None;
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
                self.log = Some(Log::default());
                self.by.clone_from(&self.server);
                if let Some(run) = item.event_log_id {
                    self.is_of(&run);
                }
                return self.is_too_large();
            }
            // Without a snapshot before them there is nothing to add to.
            _ if self.snapshot.is_none() => return false,
            _ => {}
        }
        if let Some(log) = &mut self.log {
            log.hear(&item, &raw);
            let snapshot = self.snapshot.as_ref().map_or(0, |it| it.get().len());
            if snapshot + log.bytes > LIMIT {
                self.log = None;
            }
        }
        match item.kind.as_str() {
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
                if let Some(of) = item.text_of() {
                    self.bytes += raw.get().len();
                    self.slot("item", of).deltas.push(raw);
                }
            }
            _ => {}
        }
        self.is_too_large()
    }

    fn is_too_large(&mut self) -> bool {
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
        let snapshot = self.snapshot.iter();
        let items: Vec<Arc<RawValue>> = match &self.log {
            Some(log) => { snapshot.chain(log.items.iter().flatten()) }
                .cloned()
                .collect(),
            None => {
                let slots = self.slots.iter();
                let after = slots.flat_map(|slot| slot.event.iter().chain(&slot.deltas));
                snapshot.chain(after).cloned().collect()
            }
        };
        (!items.is_empty()).then(|| Job::Thread {
            id: self.id.clone(),
            of: self.of.clone(),
            whole_by: self.by.clone().filter(|_| self.log.is_some()),
            log: self.run.clone(),
            items,
        })
    }
}

/// A thread as it was kept.
pub(crate) struct Kept {
    /// Without its sequence where it is only to be shown: then all of it is asked for.
    pub(super) fold: ThreadFold,
    /// The server that sent it ([`super::Keeper::reached`]).
    pub(super) by: Option<Arc<str>>,
    /// What is written on from here.
    pub(super) record: Record,
}

/// The kept thread, folded. None when there is none or it cannot be read.
pub(super) fn read(place: &Place, id: &str) -> Option<Kept> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct File {
        version: u32,
        thread: String,
        /// Not in a file of an older version, nor where only the newest was kept.
        #[serde(default)]
        whole_by: Option<String>,
        #[serde(default)]
        event_log_id: Option<String>,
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
    let mut by: Option<Arc<str>> = file.whole_by.map(Arc::from);
    let mut record = Record::new(id);
    record.reached(by.clone());
    for raw in file.items {
        let mut item: ThreadItem = serde_json::from_str(raw.get()).ok()?;
        if by.is_none() {
            // What was left out between them leaves holes in the numbers, and what was first heard of
            // early can be newest: the file's order counts.
            let next = fold.sequence().map(|sequence| sequence + 1);
            match &mut item {
                ThreadItem::Event { sequence, .. } => *sequence = next?,
                ThreadItem::TextDelta(delta) => delta.sequence = next?,
                _ => {}
            }
        }
        if matches!(item, ThreadItem::Synchronized { .. } | ThreadItem::Other) {
            return None;
        }
        // Each was new when it came, if only to be passed over. Where one is not now, this is not that
        // thread.
        let before = fold.sequence();
        fold.apply(item).ok()?;
        if fold.sequence() == before {
            by = None;
        }
        if by.is_some() {
            record.hear(&raw);
        }
    }
    fold.sequence()?;
    if let Some(run) = &file.event_log_id {
        record.is_of(run);
    }
    fold.is_of(file.event_log_id);
    // The server sends no row again that had come before.
    by = by.filter(|_| !fold.lacks_a_question() && !fold.has_live_subagent());
    fold.set_copied(by.is_some());
    if by.is_none() {
        record = Record::new(id);
    }
    Some(Kept { fold, by, record })
}
