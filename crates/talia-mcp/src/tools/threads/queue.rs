//! `t3_queue`: the messages that wait behind a thread's run
//! (`toolkits/thread/handlers.ts`).

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value, json};
use talia_kernel::RecordFilter;
use talia_model::{RecordField, RunId, RunStatus, ThreadId, ThreadRecords};
use unicode_segmentation::UnicodeSegmentation;

use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{id_argument, unavailable};

const PAGE: usize = 20;
const LISTED_CHARS: usize = 1000;
const READ_CHARS: usize = 16_000;

pub(super) struct Queue {
    pub services: Arc<Services>,
}

#[async_trait]
impl Tool for Queue {
    fn is_available(&self) -> bool {
        let services = &self.services;
        services.reads.get().is_some() && services.dispatcher.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let arguments = &call.arguments;
        match arguments.get("action").and_then(Value::as_str) {
            Some(action @ ("list" | "read")) => self.look(&call.caller, arguments, action).await,
            action => {
                let action = action.unwrap_or_default();
                self.change(&call.caller, arguments, action).await
            }
        }
    }
}

/// Whether a call changes the queue.
pub(super) fn writes(arguments: &Map<String, Value>) -> bool {
    !matches!(
        arguments.get("action").and_then(Value::as_str),
        Some("list" | "read")
    )
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::orchestrator("invalid_request", message)
}

/// A field the action needs. `null` counts as given, as in `beforeRunId: null`.
fn required<'a>(arguments: &'a Map<String, Value>, name: &str) -> Result<&'a Value, ToolError> {
    arguments
        .get(name)
        .ok_or_else(|| invalid(format!("This action needs `{name}`.")))
}

/// `cutQueuedText`: whole graphemes, at most `limit` code points, and never a
/// letter without the mark that follows it.
pub(in crate::tools) fn cut(text: &str, limit: usize) -> (&str, bool) {
    static MARK: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\p{M}").ok());
    let marked = |at: usize| MARK.as_ref().is_some_and(|it| it.is_match(&text[at..]));
    let mut starts = Vec::new();
    let mut count = 0;
    for (index, grapheme) in text.grapheme_indices(true) {
        count += grapheme.chars().count();
        if count > limit {
            let mut end = index;
            while end > 0 && marked(end) {
                end = starts.pop().unwrap_or(0);
            }
            return (&text[..end], true);
        }
        starts.push(index);
    }
    (text, false)
}

/// `queueEntry`.
fn entry(records: &ThreadRecords, run_id: &str, limit: usize) -> Option<Value> {
    let run = { records.runs.iter() }
        .find(|run| run.id.as_str() == run_id && run.status == RunStatus::Queued)?;
    let message = { records.messages.iter() }.find(|message| message.id == run.user_message_id)?;
    let (text, truncated) = cut(&message.text, limit);
    Some(json!({ "queuedRunId": run.id, "text": text, "truncated": truncated }))
}

impl Queue {
    /// The queued runs of a thread and their messages.
    async fn queued(&self, thread: &ThreadId) -> Result<ThreadRecords, ToolError> {
        let reads = self.services.reads()?;
        let filter = RecordFilter {
            run_statuses: Some(vec![RunStatus::Queued]),
            ..RecordFilter::default()
        };
        let records = reads.thread_records(thread, &[RecordField::Runs], filter);
        let mut records = records.await.map_err(unavailable)?;
        let messages: Vec<_> = { records.runs.iter() }
            .map(|run| run.user_message_id.clone())
            .collect();
        if !messages.is_empty() {
            let filter = RecordFilter {
                message_ids: Some(messages),
                ..RecordFilter::default()
            };
            let found = reads.thread_records(thread, &[RecordField::Messages], filter);
            records.messages = found.await.map_err(unavailable)?.messages;
        }
        Ok(records)
    }

    async fn look(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
        action: &str,
    ) -> Result<ToolOutput, ToolError> {
        let named = id_argument(arguments, "threadId");
        let (_, thread) = self.services.thread(caller, named).await?;
        let records = self.queued(&thread.id).await?;
        if action == "list" {
            let number = |key: &str| arguments.get(key).and_then(Value::as_f64);
            let cursor = number("cursor").map_or(0, |it| it as usize);
            let end = cursor.saturating_add(number("limit").map_or(PAGE, |it| it as usize));
            let runs = talia_rules::queued_runs_in_delivery_order(&records);
            let items: Vec<Value> = { runs.iter() }
                .take(end)
                .skip(cursor)
                .filter_map(|run| entry(&records, run.id.as_str(), LISTED_CHARS))
                .collect();
            let next = (end < runs.len()).then_some(end);
            let result = json!({ "items": items, "nextCursor": next });
            return Ok(output("t3_queue", &result));
        }
        required(arguments, "queuedRunId")?;
        let run = id_argument(arguments, "queuedRunId").unwrap_or_default();
        let found = entry(&records, run, READ_CHARS);
        let found = found.ok_or_else(|| invalid("The queued message was not found."))?;
        Ok(output("t3_queue", &found))
    }

    async fn change(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
        action: &str,
    ) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let named = id_argument(arguments, "threadId");
        let calling = services.writing_caller(caller, named).await?;
        required(arguments, "queuedRunId")?;
        let run = id_argument(arguments, "queuedRunId").unwrap_or_default();
        let (kind, mut command) = match action {
            "edit" => {
                let text = required(arguments, "text")?;
                ("queued-run.edit", json!({ "runId": run, "text": text }))
            }
            "reorder" => {
                required(arguments, "beforeRunId")?;
                let before = id_argument(arguments, "beforeRunId");
                (
                    "queued-run.reorder",
                    json!({ "runId": run, "beforeRunId": before }),
                )
            }
            "promote_to_steer" => {
                required(arguments, "targetRunId")?;
                let target = id_argument(arguments, "targetRunId");
                (
                    "queued-message.promote-to-steer",
                    json!({ "queuedRunId": run, "targetRunId": target }),
                )
            }
            _ => ("queued-run.cancel", json!({ "runId": run })),
        };
        let (_, thread) = services.thread(caller, named).await?;
        // An agent must not turn a person's queued message into a provider
        // sign-out. With its attachments the same text is an ordinary prompt.
        if let Some(text) = command["text"].as_str()
            && talia_rules::is_provider_sign_out_prompt(text, &[])
        {
            let records = self.queued(&thread.id).await?;
            let run = RunId::new(run).ok();
            let message = { records.runs.iter() }
                .find(|queued| Some(&queued.id) == run.as_ref())
                .map(|queued| &queued.user_message_id);
            let attachments = { records.messages.iter() }
                .find(|found| Some(&found.id) == message)
                .map(|found| &found.attachments);
            let Some(attachments) = attachments.filter(|it| !it.is_empty()) else {
                return Err(invalid(
                    "A queued message cannot be edited into a provider sign-out.",
                ));
            };
            command["attachments"] = json!(attachments);
        }
        command["type"] = json!(kind);
        command["commandId"] = json!(services.new_command_id());
        command["threadId"] = json!(thread.id);
        let dispatched = services.dispatch(&calling, command).await?;
        let result = json!({ "sequence": dispatched.sequence });
        Ok(output("t3_queue", &result))
    }
}

#[cfg(test)]
mod tests {
    use super::cut;

    #[test]
    fn a_long_message_is_cut_between_whole_graphemes() {
        assert_eq!(cut("abc", 3), ("abc", false));
        assert_eq!(cut("ab\u{1f1eb}\u{1f1f7}", 3), ("ab", true));
        assert_eq!(cut("ae\u{301}", 2), ("a", true));
    }
}
