//! For clients that ask, a turn item's body that its record already carries
//! is blanked and marked (`orchestrationV2DedupedBodies.ts`). Only a body equal
//! to the record's is blanked, so the client restores it exactly.

use std::collections::HashMap;
use std::sync::Arc;

use talia_contracts::OrchestrationV2CheckpointFileSummary as FileSummary;
use talia_contracts::lit;
use talia_model::{CheckpointId, MessageId, NodeId, Subagent, TurnItem};

use crate::projection::Projection;
use crate::wire::{address, map_items};

/// The bodies of a subagent record the client holds.
#[derive(Clone, Copy, Debug)]
pub struct SubagentBodies<'a> {
    pub prompt: &'a str,
    pub result: Option<&'a str>,
}

impl<'a> From<&'a Subagent> for SubagentBodies<'a> {
    fn from(subagent: &'a Subagent) -> Self {
        Self {
            prompt: &subagent.prompt,
            result: subagent.result.as_deref(),
        }
    }
}

/// The records the client already has.
pub trait Records {
    fn message_text(&self, id: &MessageId) -> Option<&str>;
    fn checkpoint_files(&self, id: &CheckpointId) -> Option<&[FileSummary]>;
    fn subagent(&self, id: &NodeId) -> Option<SubagentBodies<'_>>;
}

/// Which of a subagent's two bodies repeat `previous`.
fn repeated(
    prompt: &str,
    result: Option<&str>,
    previous: Option<SubagentBodies<'_>>,
) -> (bool, bool) {
    let prompt_repeats =
        !prompt.is_empty() && previous.is_some_and(|previous| previous.prompt == prompt);
    let result_repeats =
        result.is_some() && previous.is_some_and(|previous| previous.result == result);
    (prompt_repeats, result_repeats)
}

/// A `subagent.updated` repeating what was sent before.
pub fn subagent(subagent: &Subagent, previous: Option<SubagentBodies<'_>>) -> Option<Subagent> {
    let (prompt, result) = repeated(&subagent.prompt, subagent.result.as_deref(), previous);
    if !prompt && !result {
        return None;
    }
    let mut next = subagent.clone();
    if prompt {
        next.prompt = String::new();
        next.prompt_omitted = Some(lit::True);
    }
    if result {
        next.result = None;
        next.result_omitted = Some(lit::True);
    }
    Some(next)
}

/// `dedupeTurnItemBodies`. `None` leaves the item as it is.
pub fn turn_item(item: &TurnItem, records: &impl Records) -> Option<TurnItem> {
    match item {
        TurnItem::UserMessage(v) => {
            if v.text.is_empty() || records.message_text(&v.message_id) != Some(&v.text) {
                return None;
            }
            let mut v = v.clone();
            v.text = String::new();
            v.text_omitted = Some(lit::True);
            Some(TurnItem::UserMessage(v))
        }
        TurnItem::AssistantMessage(v) => {
            if v.text.is_empty() || records.message_text(&v.message_id) != Some(&v.text) {
                return None;
            }
            let mut v = v.clone();
            v.text = String::new();
            v.text_omitted = Some(lit::True);
            Some(TurnItem::AssistantMessage(v))
        }
        TurnItem::Checkpoint(v) => {
            if v.files.is_empty()
                || records.checkpoint_files(&v.checkpoint_id) != Some(v.files.as_slice())
            {
                return None;
            }
            let mut v = v.clone();
            v.files = Vec::new();
            v.files_omitted = Some(lit::True);
            Some(TurnItem::Checkpoint(v))
        }
        TurnItem::Subagent(v) => {
            let previous = records.subagent(&v.subagent_id);
            let (prompt, result) = repeated(&v.prompt, v.result.as_deref(), previous);
            if !prompt && !result {
                return None;
            }
            let mut v = v.clone();
            if prompt {
                v.prompt = String::new();
                v.prompt_omitted = Some(lit::True);
            }
            if result {
                v.result = None;
                v.result_omitted = Some(lit::True);
            }
            Some(TurnItem::Subagent(v))
        }
        _ => None,
    }
}

/// The records of a snapshot, as they go out.
struct SnapshotRecords {
    messages: HashMap<MessageId, String>,
    checkpoints: HashMap<CheckpointId, Vec<FileSummary>>,
    subagents: HashMap<NodeId, (String, Option<String>)>,
}

impl Records for SnapshotRecords {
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

/// `dedupeSnapshotBodies`: inherited rows belong to another thread, whose
/// records this projection lacks, so only local rows are deduped.
pub fn snapshot(projection: &mut Projection) {
    let records = SnapshotRecords {
        messages: projection
            .messages
            .iter()
            .map(|message| (message.id.clone(), message.text.clone()))
            .collect(),
        checkpoints: projection
            .checkpoints
            .iter()
            .map(|checkpoint| (checkpoint.id.clone(), checkpoint.files.clone()))
            .collect(),
        subagents: projection
            .subagents
            .iter()
            .map(|subagent| {
                (
                    subagent.id.clone(),
                    (subagent.prompt.clone(), subagent.result.clone()),
                )
            })
            .collect(),
    };
    map_items(projection, true, address, |item| {
        match turn_item(item, &records) {
            Some(next) => Arc::new(next),
            None => Arc::clone(item),
        }
    });
}
