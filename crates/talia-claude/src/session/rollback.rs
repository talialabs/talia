//! `rollbackThread` of `ClaudeAdapter.ts`: the thread goes back to the end of an
//! earlier turn, or to its start.

use std::path::Path;

use serde_json::{Value, json};
use talia_kernel::{Cause, cause};
use talia_model::*;
use talia_provider::{RollbackTarget, RollbackThread, ThreadSnapshot};

use super::{Shared, record, required_native_id};
use crate::adapter::{DRIVER, protocol};

/// `claudeTurnCursor`: the last message Claude wrote in the turn. A turn without
/// one has an id of the server's own.
fn cursor_of(turn: &ProviderTurn) -> Option<&str> {
    let native = turn.native_turn_ref.as_ref()?;
    let id = native.native_id.as_ref()?.as_str();
    (native.driver.as_str() == DRIVER && !id.starts_with("turn:")).then_some(id)
}

fn has_ended(turn: &ProviderTurn) -> bool {
    use talia_contracts::OrchestrationV2ProviderTurnStatus as Status;
    matches!(
        turn.status,
        Status::Completed | Status::Interrupted | Status::Failed | Status::Cancelled
    )
}

/// `claudeCursorBeforeCompaction`: a compaction can be left out without losing
/// anything a person wrote, so the turn before it will do.
pub(super) fn cursor_before_compaction<'a>(
    turns: &'a [ProviderTurn],
    turn: &ProviderTurn,
    message: Option<&Message>,
) -> Option<&'a str> {
    let message = message?;
    if message.role.as_str() != "user"
        || !talia_rules::is_compaction_command(message.text.as_str(), &message.attachments)
    {
        return None;
    }
    let earlier = turns.iter().filter(|it| it.ordinal < turn.ordinal);
    cursor_of(earlier.max_by_key(|it| it.ordinal)?)
}

/// `resolveClaudeRollbackResumeSessionAt`.
fn cursor(input: &RollbackThread) -> Result<Option<&str>, String> {
    let thread = &input.provider_thread;
    let (turn, message) = match &input.target {
        RollbackTarget::ThreadStart { .. } => {
            let metadata = thread.native_metadata.as_ref();
            let head = metadata.and_then(|it| it.fork_head_message_id.as_ref()?.as_ref());
            return Ok(head.map(|head| head.as_str()));
        }
        RollbackTarget::Turn { turn, message, .. } => (turn, message),
    };
    if turn.provider_thread_id != thread.id {
        return Err(format!(
            "Cannot roll back Claude thread {} to provider turn {}: target turn belongs to provider thread {}.",
            thread.id, turn.id, turn.provider_thread_id
        ));
    }
    if let Some(cursor) = cursor_of(turn) {
        return Ok(Some(cursor));
    }
    let mut turns = input.turns.iter();
    if !turns.any(|it| it.ordinal > turn.ordinal && has_ended(it)) {
        return Ok(None);
    }
    let before = cursor_before_compaction(&input.turns, turn, message.as_deref());
    before.map(Some).ok_or_else(|| {
        format!(
            "Cannot roll back Claude thread {} to provider turn {}: no SDK assistant message cursor was recorded for that turn.",
            thread.id, turn.id
        )
    })
}

/// `getNativeConversationHeadId`.
pub(super) fn head(thread: &ProviderThread) -> Result<Option<&str>, String> {
    let Some(head) = thread.native_conversation_head_ref.as_ref() else {
        return Ok(None);
    };
    let of = |what: &str| format!("Provider thread {} has a {what}", thread.id);
    if head.driver.as_str() != DRIVER {
        return Err(of("non-Claude native conversation head reference."));
    }
    let id = head.native_id.as_ref();
    let id =
        id.ok_or_else(|| of("Claude native conversation head reference without a native id."))?;
    Ok(Some(id.as_str()))
}

impl Shared {
    pub(super) async fn roll_back(&self, input: &RollbackThread) -> Result<ThreadSnapshot, Cause> {
        // A turn that is being started comes first, and is then in the way.
        let _turns = self.turns.lock().await;
        let thread = &input.provider_thread;
        if let Some((turn, _)) = self.lock().events.active_turn() {
            return Err(cause(protocol(format!(
                "Cannot roll back Claude provider thread {} while provider turn {turn} is active.",
                thread.id
            ))));
        }
        let native = required_native_id(thread).map_err(cause)?;
        self.close_live_of(native).await;
        self.lock().events.app_context_forgotten(native);

        let cwd = Path::new(self.session.cwd.as_str());
        let cursor = match cursor(input).map_err(cause)? {
            None => None,
            Some(cursor) => {
                let copy = self.transcripts.copied_cursor(native, cwd, cursor).await;
                Some(copy.unwrap_or_else(|| cursor.to_owned()))
            }
        };
        let to_start = matches!(input.target, RollbackTarget::ThreadStart { .. });
        // Going back to a turn without a cursor removes nothing from Claude's
        // conversation. In an imported thread the turns stay for the other server,
        // also those that the session of its own here took over from there.
        let host = &self.adapter.host;
        let shared = host.is_shared(native) || { thread.app_thread_id.as_ref() }
            .is_some_and(|thread| host.is_imported(thread));
        if (to_start || cursor.is_some()) && !shared {
            let undone = match head(thread) {
                Ok(head) => {
                    let at = cursor.as_deref();
                    let undone = self.transcripts.undo_memory_writes(native, cwd, head, at);
                    undone.await.map_err(|error| error.to_string())
                }
                Err(error) => Err(error),
            };
            if let Err(error) = undone {
                tracing::warn!(%error, "Claude's notes of the removed turns were not undone");
            }
        }

        let thread = match cursor {
            None if to_start => self.fresh_thread(thread),
            cursor => self.rewound_thread(input, cursor),
        };
        Ok(ThreadSnapshot {
            provider_thread: thread.map_err(cause)?,
            messages: Vec::new(),
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        })
    }

    /// Nothing of the conversation is left, so a new one takes its place.
    fn fresh_thread(
        &self,
        old: &ProviderThread,
    ) -> Result<ProviderThread, talia_provider::AdapterError> {
        let mut thread = self.new_thread(json!(old.app_thread_id));
        thread["ownerNodeId"] = json!(old.owner_node_id);
        thread["forkedFrom"] = json!(old.forked_from);
        thread["handoffIds"] = json!(old.handoff_ids);
        record(thread)
    }

    fn rewound_thread(
        &self,
        input: &RollbackThread,
        cursor: Option<String>,
    ) -> Result<ProviderThread, talia_provider::AdapterError> {
        let mut thread = json!(input.provider_thread);
        if let Some(metadata) = thread["nativeMetadata"].as_object_mut() {
            metadata.shift_remove("claudeDeliveredAppContext");
        }
        thread["providerSessionId"] = json!(self.session_id);
        thread["nativeConversationHeadRef"] = cursor.map_or(
            Value::Null,
            |cursor| json!({ "driver": DRIVER, "nativeId": cursor, "strength": "weak" }),
        );
        thread["status"] = json!("idle");
        thread["lastRunOrdinal"] = match input.target {
            RollbackTarget::ThreadStart { .. } => json!(0),
            RollbackTarget::Turn { run_ordinal, .. } => json!(run_ordinal),
        };
        thread["updatedAt"] = json!(self.adapter.host.env.now());
        record(thread)
    }
}
