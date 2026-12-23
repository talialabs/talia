//! The records of a turn's items (`publishItem`, `emitRetry`).

use serde_json::{Map, Value, json};
use talia_claude_events::shared::{Kind, Report};
use talia_contracts::{
    OrchestrationV2NotificationSourceMonitorPullRequestSectionOutcome as Outcome,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_model::*;
use talia_provider::AdapterEvent;
use talia_provider::failure::{FailureInput, FailurePlace, provider_failure, retry_item};

use super::{State, Turn};
use crate::presentation::{item_status, tool_presentation};
use crate::protocol::Item;

/// Tools whose calls are shown by rows of their own.
const WITH_OWN_ROWS: [&str; 3] = ["write_todos", "request_user_input", "workflow"];

/// The roster lists a child under its turn item's native id, so that readers
/// can pair the two.
pub(super) fn task_id(item: &Item) -> String {
    if item.kind != "subagent" {
        return item.item_id.clone();
    }
    [&item.child_session_id, &item.subagent_id]
        .into_iter()
        .flatten()
        .find(|it| !it.is_empty())
        .unwrap_or(&item.item_id)
        .clone()
}

fn description(item: &Item) -> Option<&str> {
    item.objective
        .as_deref()
        .or(item.entry_id.as_deref())
        .or(item.fallback_text.as_deref())
}

/// `formatDuration`.
fn duration(millis: u64) -> String {
    if millis < 1_000 {
        return format!("{}ms", millis.max(1));
    }
    if millis < 10_000 {
        let tenths = (millis + 50) / 100;
        return if tenths.is_multiple_of(10) {
            format!("{}s", tenths / 10)
        } else {
            format!("{}.{}s", tenths / 10, tenths % 10)
        };
    }
    let total = (millis + 500) / 1_000;
    if total < 60 {
        return format!("{total}s");
    }
    let (hours, minutes, seconds) = (total / 3_600, total % 3_600 / 60, total % 60);
    let mut parts = Vec::new();
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}m"));
    }
    if seconds > 0 || minutes > 0 {
        parts.push(format!("{seconds}s"));
    }
    parts.join(" ")
}

/// The ids and place of one item of a turn.
pub(super) struct Base {
    pub id: TurnItemId,
    pub node: NodeId,
    pub ordinal: u64,
    pub started: Timestamp,
    pub fields: Map<String, Value>,
}

impl State {
    pub(super) fn item_identity(&self, turn: &Turn, native: &str) -> String {
        format!(
            "{}:{}:{}:{native}",
            self.instance, turn.provider_thread, turn.native
        )
    }

    /// `baseItem`.
    pub(super) fn base(&self, turn: &mut Turn, native: &str, time: Timestamp) -> Base {
        let ordinal = turn.ordinal(native);
        let started = *turn.started.entry(native.to_owned()).or_insert(time);
        let identity = self.item_identity(turn, native);
        let id = derive::turn_item_from_provider_item(&self.driver, &identity);
        let node = derive::node_from_provider_item(&self.driver, &identity);
        let value = json!({
            "id": id,
            "nodeId": node,
            "threadId": turn.thread,
            "runId": turn.run,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": self.native_ref(native),
            "parentItemId": null,
            "ordinal": ordinal,
            "startedAt": started,
            "updatedAt": time,
        });
        let Value::Object(fields) = value else {
            unreachable!("an object was made");
        };
        Base {
            id,
            node,
            ordinal,
            started,
            fields,
        }
    }

    /// `emitRetry`.
    pub(super) fn retry_row(&self, turn: &mut Turn, index: usize, status: ItemStatus) {
        let time = self.now();
        let Some(native) = turn.retries.get(index).map(|row| row.native.clone()) else {
            return;
        };
        let base = self.base(turn, &native, time);
        let row = &turn.retries[index];
        // Clients show the message alone, so a waiting row carries its delay.
        let message = if status == ItemStatus::Running {
            let delay = row.retry.retry_delay_ms.unwrap_or(0);
            format!("{}. Retrying in {}.", row.cause, duration(delay))
        } else {
            row.cause.clone()
        };
        let failure = provider_failure(FailureInput {
            message: Some(&message),
            code: row.code.as_deref(),
            class: Some(talia_contracts::OrchestrationV2ProviderFailureClass::ProviderError),
            retryable: Some(true),
            ..FailureInput::default()
        });
        let place = FailurePlace {
            // A long turn can retry several times, so each chain has its row.
            id: Some(base.id),
            driver: self.driver.clone(),
            thread: turn.thread.clone(),
            run: Some(turn.run.clone()),
            node: Some(turn.root_node.clone()),
            provider_thread: turn.provider_thread.clone(),
            provider_turn: turn.id.clone(),
            ordinal: base.ordinal,
        };
        let item = retry_item(
            place,
            failure,
            row.retry.clone(),
            status,
            base.started,
            time,
        );
        self.emit(AdapterEvent::TurnItemUpdated {
            item: Box::new(item),
            rate_limited: None,
            retry_model: None,
            session_scoped: false,
        });
    }

    /// Muse sends no word of having recovered, so what the model says, or the
    /// end of the turn, closes the open rows.
    pub(super) fn settle_retries(&self, turn: &mut Turn, status: ItemStatus) {
        for index in 0..turn.retries.len() {
            if std::mem::take(&mut turn.retries[index].running) {
                self.retry_row(turn, index, status);
            }
        }
    }

    /// `itemStatus`.
    pub(super) fn status_of(item: &Item) -> &'static str {
        let status = item_status(item);
        if status == "running"
            && item.kind == "subagent"
            && item.control_status.as_deref() == Some("resultReady")
        {
            "completed"
        } else {
            status
        }
    }

    pub(super) fn sync_background(&mut self, current: Option<&Turn>) {
        let tasks: Vec<Value> = self
            .observed
            .iter()
            .map(|(id, owner)| {
                let turn = current
                    .filter(|turn| turn.native == *owner)
                    .or_else(|| self.turns.get(owner));
                let item = turn.and_then(|turn| turn.items.get(id));
                let mut task = json!({
                    "taskId": item.map_or_else(|| id.clone(), task_id),
                    "kind": if item.is_some_and(|it| it.kind == "subagent") {
                        "subagent"
                    } else {
                        "background_task"
                    },
                });
                if let Some(words) = item.and_then(description).filter(|it| !it.is_empty()) {
                    task["description"] = words.into();
                }
                task
            })
            .collect();
        self.thread_changed(json!({ "pendingBackgroundTasks": tasks }));
    }

    /// Keeps the list of what goes on beside the turn up to date.
    fn observe(&mut self, turn: &mut Turn, item: &Item, status: &str) {
        let was_running = self.observed.contains_key(&item.item_id);
        if status == "running" {
            self.observed
                .insert(item.item_id.clone(), turn.native.clone());
        } else if self.observed.shift_remove(&item.item_id).is_some()
            && self.active.as_deref() != Some(&turn.native)
        {
            self.finished_background.push(Report {
                kind: if item.kind == "subagent" {
                    Kind::Subagent
                } else {
                    Kind::Task
                },
                label: description(item).map(str::to_owned),
                outcome: match status {
                    "completed" => Outcome::Completed,
                    "cancelled" => Outcome::Cancelled,
                    _ => Outcome::Failed,
                },
                thread: None,
                exit_code: None,
            });
        }
        let running = self.observed.contains_key(&item.item_id);
        // Muse reveals a subagent's ids over several revisions, so a running
        // child is listed again whenever the id its row carries moves.
        let task = task_id(item);
        let listed = self.thread.as_ref().is_some_and(|thread| {
            json!(thread)["pendingBackgroundTasks"]
                .as_array()
                .is_some_and(|tasks| tasks.iter().any(|it| it["taskId"] == task.as_str()))
        });
        if was_running != running || (running && !listed) {
            // The item is the newest of its turn.
            turn.items.insert(item.item_id.clone(), item.clone());
            self.sync_background(Some(turn));
        }
    }

    /// `publishItem`. `terminal` is the status of a turn that ends with the
    /// item still open.
    pub(super) fn publish_item(
        &mut self,
        turn: &mut Turn,
        item: &Item,
        terminal: Option<&'static str>,
    ) {
        // The reminder of skills runs on every step of the model: housekeeping.
        if item.kind == "userMessage" || item.kind == "reminderChild" {
            return;
        }
        if item.kind == "toolCall"
            && item
                .tool
                .as_deref()
                .is_some_and(|tool| WITH_OWN_ROWS.contains(&tool))
            && item.status != "failed"
        {
            return;
        }
        let time = self.now();
        let status = terminal.unwrap_or_else(|| Self::status_of(item));
        if item.kind == "subagent" || item.kind == "workflow" {
            self.observe(turn, item, status);
        }
        let streaming = status == "running";
        let completed = (!streaming).then_some(time);
        let mut base = self.base(turn, &item.item_id, time);
        base.fields.insert("status".to_owned(), status.into());
        base.fields
            .insert("completedAt".to_owned(), json!(completed));
        base.fields.insert("title".to_owned(), json!(item.tool));
        if item.kind == "subagent" {
            self.publish_subagent(turn, item, base, status, time);
            return;
        }
        let summary = item.summary.as_ref().map(|it| it.join("\n"));
        let text = item
            .text
            .clone()
            .or(summary)
            .or_else(|| item.fallback_text.clone())
            .unwrap_or_default();
        let mut fields = base.fields.clone();
        let kind = match item.kind.as_str() {
            "agentMessage" => {
                let identity = self.item_identity(turn, &item.item_id);
                let message = derive::message_from_provider_item(&self.driver, &identity);
                self.message(json!({
                    "id": message,
                    "threadId": turn.thread,
                    "runId": turn.run,
                    "nodeId": base.node,
                    "role": "assistant",
                    "text": text,
                    "attachments": [],
                    "streaming": streaming,
                    "createdBy": "agent",
                    "creationSource": "provider",
                    "createdAt": base.started,
                    "updatedAt": time,
                }));
                fields.insert("type".to_owned(), "assistant_message".into());
                fields.insert("messageId".to_owned(), json!(message));
                fields.insert("text".to_owned(), text.into());
                fields.insert("streaming".to_owned(), streaming.into());
                "assistant_message"
            }
            "reasoning" => {
                fields.insert("type".to_owned(), "reasoning".into());
                fields.insert("text".to_owned(), text.into());
                fields.insert("streaming".to_owned(), streaming.into());
                "reasoning"
            }
            "compaction" => {
                fields.insert("type".to_owned(), "compaction".into());
                fields.insert("driver".to_owned(), json!(self.driver));
                let summary = Some(text)
                    .filter(|it| !it.is_empty())
                    .or_else(|| item.reason.clone());
                if let Some(summary) = summary {
                    fields.insert("summary".to_owned(), summary.into());
                }
                "tool_call"
            }
            _ => {
                fields.extend(tool_presentation(item, status));
                "tool_call"
            }
        };
        self.node(json!({
            "id": base.node,
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": turn.root_node,
            "rootNodeId": turn.root_node,
            "kind": kind,
            "status": status,
            "countsForRun": false,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": base.fields["nativeItemRef"],
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": base.started,
            "completedAt": completed,
        }));
        self.item(Value::Object(fields));
        if item.kind == "workflow" {
            self.publish_workflow_agents(turn, item, &base, status);
        }
    }
}
