//! `forkThread` of `ClaudeAdapter.ts`: another thread goes on from a copy of this
//! conversation, which Claude's transcript files are enough for.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use talia_claude_cli::transcripts::{ForkError, ForkOptions};
use talia_kernel::{Cause, cause};
use talia_model::*;
use talia_provider::{AdapterError, ForkThread};

use super::rollback::{cursor_before_compaction, head};
use super::{Shared, record, required_native_id};
use crate::adapter::{driver, protocol};

/// `ClaudeAgentSdkQueryRunnerError`: upstream copies with the SDK, and the user
/// reads this.
#[derive(Debug, thiserror::Error)]
#[error("Claude Agent SDK query failed.")]
struct NotCopied(#[source] ForkError);

/// `resolveClaudeForkUpToMessageId`: the last message the copy keeps; all of
/// them without one.
fn cursor(input: &ForkThread) -> Result<Option<String>, Cause> {
    let Some(wanted) = &input.turn else {
        return Ok(None);
    };
    let source = &input.source;
    let refused = |why: String| {
        cause(AdapterError::ForkThread {
            driver: driver(),
            thread: source.id.clone(),
            cause: Some(cause(why)),
        })
    };
    let turns = input.source_turns.iter();
    let turns = turns.filter(|turn| turn.provider_thread_id == source.id);
    let turns: Vec<ProviderTurn> = turns.cloned().collect();
    let turn = turns.iter().find(|turn| turn.id == *wanted);
    let turn = turn.ok_or_else(|| {
        refused(format!(
            "Cannot fork Claude thread from provider turn {wanted}: source turn was not found in provider thread {}.",
            source.id
        ))
    })?;
    let native = turn.native_turn_ref.as_ref();
    let native = native.and_then(|native| native.native_id.as_ref());
    if let Some(native) = native.filter(|native| !native.starts_with("turn:")) {
        return Ok(Some(native.to_string()));
    }
    // The head marks the end of this turn only while nothing was written after
    // it. A rollback moves the head and leaves the turns in the transcript.
    if !turns.iter().any(|later| later.ordinal > turn.ordinal) {
        let head = head(source).map_err(|why| cause(protocol(why)))?;
        return Ok(head.map(str::to_owned));
    }
    let before = cursor_before_compaction(&turns, turn, input.message.as_ref());
    before.map(|cursor| Some(cursor.to_owned())).ok_or_else(|| {
        refused(format!(
            "Cannot fork Claude thread from prior provider turn {wanted}: no SDK assistant message cursor was recorded for that turn."
        ))
    })
}

impl Shared {
    pub(super) async fn fork(&self, input: &ForkThread) -> Result<ProviderThread, Cause> {
        // A turn that is being started comes first, and is then in the way.
        let _turns = self.turns.lock().await;
        let source = &input.source;
        if let Some((turn, _)) = self.lock().events.active_turn() {
            return Err(cause(protocol(format!(
                "Cannot fork Claude provider thread {} while provider turn {turn} is active.",
                source.id
            ))));
        }
        let native = required_native_id(source).map_err(cause)?;
        self.close_live_of(native).await;
        let cwd = Path::new(self.session.cwd.as_str());
        let up_to = match cursor(input)? {
            None => None,
            Some(cursor) => {
                let copy = self.transcripts.copied_cursor(native, cwd, &cursor).await;
                Some(copy.unwrap_or(cursor))
            }
        };
        // A project that moved still has its transcript under the old folder,
        // so every folder is searched.
        let options = ForkOptions {
            up_to_message_id: up_to,
            ..ForkOptions::default()
        };
        let host = &self.adapter.host;
        let (ids, clock) = (Arc::clone(&host.ids), Arc::clone(&host.env.clock));
        let copy = self.transcripts.fork_session(native, options, ids, clock);
        let copy = copy.await.map_err(|error| cause(NotCopied(error)))?;
        self.lock().opened.insert(copy.clone());

        // Going back to the start of the fork ends here.
        let messages = self.transcripts.session_messages(&copy, None).await;
        let head = messages.last().and_then(|last| last["uuid"].as_str());
        // The files of the source stay in the copy, also when it ends earlier.
        let metadata = source.native_metadata.as_ref();
        let budget = metadata.and_then(|metadata| metadata.claude_attachment_budget.as_ref());
        let mut thread = self.thread_of(json!(input.target_thread), &copy);
        thread["ownerNodeId"] = json!(input.owner_node);
        thread["forkedFrom"] = json!({ "providerThreadId": source.id });
        if let Some(turn) = &input.turn {
            thread["forkedFrom"]["providerTurnId"] = json!(turn);
        }
        if let Some(head) = head {
            thread["nativeMetadata"]["forkHeadMessageId"] = json!(head);
        }
        if let Some(Some(budget)) = budget {
            thread["nativeMetadata"]["claudeAttachmentBudget"] = json!(budget);
        }
        record(thread).map_err(cause)
    }
}
