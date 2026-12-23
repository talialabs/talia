//! Events that replace a whole record make earlier ones of the same record
//! worthless to a client that has not read them yet
//! (`ThreadLiveEventCoalescer.ts`).

use std::collections::HashMap;

use talia_contracts::OrchestrationV2ConversationMessageRole as Role;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::{EventBody, TurnItem};

use crate::Live;

pub(crate) const MAX_PENDING: usize = 512;

/// What a later event must share to replace this one, for the events that a
/// later one can replace.
fn key(live: &Live) -> Option<String> {
    let event = &live.event;
    let prefix = |kind: &str| {
        let run = event.run_id.as_ref().map_or("", |run| run.as_str());
        format!("{}\0{run}\0{kind}", event.thread_id.as_str())
    };
    match &event.body {
        EventBody::MessageUpdated(message) => (message.role == Role::Assistant
            && message.streaming)
            .then(|| format!("{}\0{}", prefix("message.updated"), message.id.as_str())),
        EventBody::TurnItemUpdated(item) => {
            if talia_timeline::item::status(item) != ItemStatus::Running {
                return None;
            }
            let kind = match &**item {
                TurnItem::AssistantMessage(item) if item.streaming => "assistant_message",
                TurnItem::Reasoning(item) if item.streaming => "reasoning",
                TurnItem::CommandExecution(_) => "command_execution",
                TurnItem::FileChange(_) => "file_change",
                TurnItem::FileSearch(_) => "file_search",
                TurnItem::WebSearch(_) => "web_search",
                TurnItem::DynamicTool(_) => "dynamic_tool",
                _ => return None,
            };
            Some(format!(
                "{}\0{kind}\0{}",
                prefix("turn-item.updated"),
                talia_timeline::item::id(item).as_str()
            ))
        }
        _ => None,
    }
}

/// The events held back, oldest first. A survivor keeps its place in the log,
/// so a resume cursor cannot skip an unrelated earlier update.
#[derive(Default)]
pub(crate) struct Coalescer {
    pending: Vec<Option<Live>>,
    held: usize,
    latest: HashMap<String, usize>,
    /// The record last updated by each kind of event. Both families keep
    /// insertion order, so a switch between records stops the merging.
    last: HashMap<&'static str, String>,
}

impl Coalescer {
    pub fn is_empty(&self) -> bool {
        self.held == 0
    }

    pub fn len(&self) -> usize {
        self.held
    }

    /// Takes one event; returns those that must go out now, and the sequence of
    /// the one that it replaced.
    pub fn offer(&mut self, live: Live) -> (Vec<Live>, Option<i64>) {
        let Some(key) = key(&live) else {
            self.pending.push(Some(live));
            self.held += 1;
            return (self.flush(), None);
        };
        let kind = live.event.body.kind();
        if self.last.get(kind).is_some_and(|last| *last != key) {
            self.latest.clear();
        }
        self.last.insert(kind, key.clone());
        let previous = self.latest.insert(key, self.pending.len());
        let replaced = previous.and_then(|previous| self.pending[previous].take());
        let replaced = replaced.map(|replaced| replaced.sequence);
        if replaced.is_some() {
            self.held -= 1;
        }
        self.pending.push(Some(live));
        self.held += 1;
        if self.held >= MAX_PENDING {
            return (self.flush(), replaced);
        }
        // Without this a client that takes long would hold a place for each.
        if self.pending.len() >= 2 * MAX_PENDING {
            self.close_gaps();
        }
        (Vec::new(), replaced)
    }

    fn close_gaps(&mut self) {
        let mut places = HashMap::new();
        let old = std::mem::take(&mut self.pending);
        for (place, live) in old.into_iter().enumerate() {
            if live.is_some() {
                places.insert(place, self.pending.len());
                self.pending.push(live);
            }
        }
        // Each place in `latest` has its event.
        for place in self.latest.values_mut() {
            *place = places.get(place).copied().unwrap_or(*place);
        }
    }

    pub fn flush(&mut self) -> Vec<Live> {
        self.latest.clear();
        self.last.clear();
        self.held = 0;
        self.pending.drain(..).flatten().collect()
    }
}

/// `coalesceLiveUpdatedEvents`, for a replay.
pub(crate) fn coalesce(events: Vec<Live>) -> Vec<Live> {
    let mut coalescer = Coalescer::default();
    // Only the count bound differs: a replay is never longer than it.
    let mut out: Vec<Live> = events
        .into_iter()
        .flat_map(|live| coalescer.offer(live).0)
        .collect();
    out.extend(coalescer.flush());
    out
}
