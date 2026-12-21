//! One subscription's view of what it has sent: the compact forms a client
//! opted into depend on the records it already holds.

use std::collections::VecDeque;

use serde_json::{Map, Value};
use talia_contracts::OrchestrationV2CheckpointFileSummary as FileSummary;
use talia_model::{CheckpointId, EventBody, MessageId, NodeId};
use talia_prims::js::utf16_len;
use talia_timeline::dedupe::{self, Records, SubagentBodies};
use talia_timeline::{Projection, wire};

use crate::Live;
use crate::delta::{Deltas, Out, TextDelta};
use crate::input::Input;

const MEMORY: usize = 32;

/// The newest values by key, as upstream's size bounded maps keep them.
pub(crate) struct Recent<K, V>(VecDeque<(K, V)>);

impl<K, V> Default for Recent<K, V> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<K: PartialEq, V> Recent<K, V> {
    pub fn get(&self, key: &K) -> Option<&V> {
        self.0
            .iter()
            .find(|(held, _)| held == key)
            .map(|(_, value)| value)
    }

    pub fn remove(&mut self, key: &K) {
        self.0.retain(|(held, _)| held != key);
    }

    /// Puts `key` last and forgets the oldest beyond the bound.
    pub fn remember(&mut self, key: K, value: V) {
        self.remove(&key);
        self.0.push_back((key, value));
        if self.0.len() > MEMORY {
            self.0.pop_front();
        }
    }
}

/// `makeLiveBodyDeduper`. A record event comes before the turn item that
/// repeats its body, so the item ships blank and marked.
#[derive(Default)]
struct LiveDedupe {
    messages: Recent<MessageId, String>,
    checkpoints: Recent<CheckpointId, Vec<FileSummary>>,
    subagents: Recent<NodeId, (String, Option<String>)>,
}

impl Records for LiveDedupe {
    fn message_text(&self, id: &MessageId) -> Option<&str> {
        self.messages.get(id).map(String::as_str)
    }

    fn checkpoint_files(&self, id: &CheckpointId) -> Option<&[FileSummary]> {
        self.checkpoints.get(id).map(Vec::as_slice)
    }

    fn subagent(&self, id: &NodeId) -> Option<SubagentBodies<'_>> {
        self.subagents
            .get(id)
            .map(|(prompt, result)| SubagentBodies {
                prompt,
                result: result.as_deref(),
            })
    }
}

impl LiveDedupe {
    /// The client now holds exactly the snapshot's records.
    fn snapshot(&mut self, records: &Projection) {
        for message in &records.messages {
            self.messages
                .remember(message.id.clone(), message.text.clone());
        }
        for checkpoint in &records.checkpoints {
            self.checkpoints
                .remember(checkpoint.id.clone(), checkpoint.files.clone());
        }
        for subagent in &records.subagents {
            self.subagents.remember(
                subagent.id.clone(),
                (subagent.prompt.clone(), subagent.result.clone()),
            );
        }
    }

    fn delta(&mut self, delta: &TextDelta) {
        if delta.target != "message" {
            return;
        }
        let Ok(id) = MessageId::try_from(delta.id.clone()) else {
            return;
        };
        match self.messages.get(&id) {
            Some(held) if utf16_len(held) == delta.offset => {
                let next = format!("{held}{}", delta.chunk);
                self.messages.remember(id, next);
            }
            _ => self.messages.remove(&id),
        }
    }

    fn event(&mut self, body: &mut EventBody) {
        match body {
            EventBody::MessageUpdated(message) => self
                .messages
                .remember(message.id.clone(), message.text.clone()),
            EventBody::CheckpointCaptured(checkpoint) => self
                .checkpoints
                .remember(checkpoint.id.clone(), checkpoint.files.clone()),
            EventBody::SubagentUpdated(subagent) => {
                let sent = (
                    subagent.id.clone(),
                    (subagent.prompt.clone(), subagent.result.clone()),
                );
                let previous = self.subagent(&subagent.id);
                if let Some(next) = dedupe::subagent(subagent, previous) {
                    **subagent = next;
                }
                self.subagents.remember(sent.0, sent.1);
            }
            EventBody::TurnItemUpdated(item) => {
                if let Some(next) = dedupe::turn_item(item, self) {
                    **item = next;
                }
            }
            _ => {}
        }
    }
}

pub(crate) struct Encoder {
    deltas: Option<Deltas>,
    compact_item_bodies: bool,
    dedupe: Option<LiveDedupe>,
}

impl Encoder {
    pub fn new(input: &Input) -> Self {
        Self {
            deltas: input.accept_text_deltas.then(Deltas::default),
            compact_item_bodies: input.accept_compact_item_bodies,
            dedupe: input.accept_deduped_bodies.then(LiveDedupe::default),
        }
    }

    /// The snapshot item, from the fields after `kind` and the records in
    /// them.
    pub fn snapshot(&mut self, fields: Map<String, Value>, records: &Projection) -> Value {
        if let Some(deltas) = &mut self.deltas {
            deltas.snapshot(records, fields.contains_key("turnItemsOmitLocalVisible"));
        }
        if let Some(dedupe) = &mut self.dedupe {
            dedupe.snapshot(records);
        }
        let mut item = Map::new();
        item.insert("kind".into(), "snapshot".into());
        item.extend(fields);
        item.into()
    }

    /// Events pulled together go out together. Bodies are compacted after the
    /// deltas: a settling item's last chunk must match its full text.
    pub fn events(&mut self, events: Vec<Live>) -> Result<Vec<Value>, serde_json::Error> {
        let events = match &mut self.deltas {
            Some(deltas) => deltas.encode(events),
            None => events
                .into_iter()
                .map(|live| Out::Event(Box::new(live)))
                .collect(),
        };
        events
            .into_iter()
            .map(|out| match out {
                Out::Delta(delta) => {
                    if let Some(dedupe) = &mut self.dedupe {
                        dedupe.delta(&delta);
                    }
                    serde_json::to_value(delta)
                }
                Out::Event(mut live) => {
                    let body = &mut live.event.draft.body;
                    if self.compact_item_bodies {
                        wire::compact_event(body);
                    }
                    if let Some(dedupe) = &mut self.dedupe {
                        dedupe.event(body);
                    }
                    serde_json::to_value(live.item())
                }
            })
            .collect()
    }
}
