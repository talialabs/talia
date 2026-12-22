//! What Muse writes, one notification at a time (`handleNotification`).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_claude_events::shared::notification;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::*;
use talia_provider::{ContinuationDelivery, ContinuationRequest};
use tokio::sync::mpsc;

use super::finish::End;
use super::{Inbox, Retry, Shared, State, Turn, Wake};
use crate::msp::Incoming;
use crate::protocol::{self, Item};

const FLUSH: Duration = Duration::from_millis(50);
/// Of these, one that does not read is skipped.
const INFORMATIONAL: [&str; 6] = [
    "session/contextUsage",
    "session/tokenUsage",
    "session/todoListChanged",
    "turn/retryScheduled",
    "turn/modelRetryScheduled",
    "usage/changed",
];
/// Reminders and the like can start while the model is still asked again.
const MODEL_OUTPUT: [&str; 3] = ["agentMessage", "reasoning", "toolCall"];
const ITEM_EVENTS: [&str; 3] = ["item/started", "item/updated", "item/completed"];

pub(super) fn spawn(shared: Arc<Shared>, mut inbox: mpsc::UnboundedReceiver<Inbox>) {
    let ended = shared.ended.clone();
    tokio::spawn(async move {
        let run = async {
            while let Some(entry) = inbox.recv().await {
                let mut state = shared.state.lock().await;
                shared.entry(&mut state, entry);
            }
        };
        tokio::select! {
            () = ended.cancelled() => {}
            () = run => {}
        }
    });
}

impl Shared {
    fn entry(self: &Arc<Self>, state: &mut State, entry: Inbox) {
        match entry {
            Inbox::Flush { turn } => {
                let Some(mut turn) = state.take_turn(&turn) else {
                    return;
                };
                turn.flush_scheduled = false;
                if state.active.as_deref() == Some(&turn.native) {
                    for id in std::mem::take(&mut turn.dirty) {
                        if let Some(item) = turn.items.get(&id).cloned() {
                            state.publish_item(&mut turn, &item, None);
                        }
                    }
                }
                state.put_turn(turn);
            }
            Inbox::Muse { epoch, event } => {
                if epoch != state.epoch {
                    return;
                }
                match event {
                    Incoming::Failed(detail) => self.fail_host(state, &detail),
                    Incoming::Notification { method, params } => {
                        self.handle(state, &method, &params);
                    }
                }
            }
        }
    }

    /// `onUsageLimits`: the report belongs to the instance, not to the thread.
    fn publish_limits(&self, usage: &Value) {
        if !self.instance.usage.keep(usage) {
            return;
        }
        let host = &self.instance.host;
        if let Some(reports) = &host.rate_limits {
            reports.rate_limit(&self.instance.id, usage);
        }
        if let Some(snapshots) = &host.snapshots {
            snapshots.restate(&self.instance.id);
        }
    }

    pub(super) fn handle(self: &Arc<Self>, state: &mut State, method: &str, params: &Value) {
        if let Err(problem) = self.notified(state, method, params) {
            if INFORMATIONAL.contains(&method) {
                tracing::warn!(method, problem, "skipped an unreadable Muse notification");
            } else {
                tracing::warn!(method, problem, "Muse sent what cannot be read");
                self.fail_host(state, &problem);
            }
        }
    }

    fn notified(
        self: &Arc<Self>,
        state: &mut State,
        method: &str,
        params: &Value,
    ) -> Result<(), String> {
        const INVALID: &str = "Invalid Muse protocol response";
        let invalid = |_| INVALID.to_owned();
        if !params.is_object() {
            return Err(INVALID.to_owned());
        }
        // The account's limits, which no session owns.
        if method == "usage/changed" {
            let window = &params["window"];
            let weekly = &params["weekly"];
            if [
                &params["observedAtMs"],
                &window["usedPercent"],
                &window["windowDurationMins"],
                &window["resetsAtMs"],
                &weekly["usedPercent"],
                &weekly["resetsAtMs"],
            ]
            .iter()
            .any(|it| it.as_f64().is_none())
            {
                return Err(INVALID.to_owned());
            }
            state.usage = Some(params.clone());
            self.publish_limits(params);
            return Ok(());
        }
        if params["sessionId"].as_str() != state.native_session.as_deref()
            || state.native_session.is_none()
        {
            return Ok(());
        }
        if method == "view/gap" {
            return Err("Muse delivery gap requires session recovery".to_owned());
        }
        if method == "session/contextUsage" {
            return state.context_usage(params).map_err(invalid);
        }
        let item = if ITEM_EVENTS.contains(&method) {
            Some(protocol::item(&params["item"]).map_err(invalid)?)
        } else {
            None
        };
        // An agent that outlives its turn.
        if let Some(item) = &item
            && let Some(owner) = state.observed.get(&item.item_id).cloned()
            && state.active.as_ref() != Some(&owner)
            && item.turn_id.as_deref() == Some(&owner)
        {
            if let Some(mut turn) = state.take_turn(&owner) {
                let newer = turn
                    .items
                    .get(&item.item_id)
                    .is_none_or(|previous| item.revision > previous.revision);
                if newer {
                    turn.items.insert(item.item_id.clone(), item.clone());
                    state.publish_item(&mut turn, item, None);
                }
                state.put_turn(turn);
            }
            return Ok(());
        }
        // A child's approval names its own run and can outlive turns.
        if !params["subagentOrigin"].is_null() && method.starts_with("approval/") {
            return state
                .request_notification(self, method, params, None)
                .map_err(invalid);
        }
        if method == "turn/started"
            && let Some(turn) = params["turnId"].as_str()
        {
            self.turn_started(state, turn);
        }
        // Muse compacts the latest run, which can be the one held; the item
        // of the compaction ends that turn.
        let compacting = state.running().is_some_and(|turn| turn.compact)
            && item.as_ref().is_some_and(|item| item.kind == "compaction");
        if !compacting {
            let named = params["turnId"]
                .as_str()
                .or_else(|| item.as_ref().and_then(|item| item.turn_id.as_deref()));
            let active = state.active.clone();
            let mut held = state.held_wake();
            if let Some(wake) = held.as_mut()
                && active.as_deref() != Some(&wake.native)
                && named == Some(wake.native.as_str())
            {
                wake.events.push((method.to_owned(), params.clone()));
                return Ok(());
            }
        }
        let Some(mut turn) = state.take_active() else {
            return Ok(());
        };
        let result = self.of_turn(state, &mut turn, method, params, item);
        state.put_turn(turn);
        result
    }

    /// Muse started a turn that nobody asked for: agents of an earlier turn
    /// have reported.
    fn turn_started(self: &Arc<Self>, state: &mut State, turn: &str) {
        if state.active.as_deref() == Some(turn)
            || state
                .held_wake()
                .as_ref()
                .is_some_and(|wake| wake.native == turn)
        {
            return;
        }
        if let Some(mut running) = state.take_active() {
            if !running.compact {
                running.joined.insert(turn.to_owned());
                state.put_turn(running);
                return;
            }
            state.put_turn(running);
            return;
        }
        if state.held_wake().is_some() {
            return;
        }
        *state.held_wake() = Some(Wake {
            native: turn.to_owned(),
            events: Vec::new(),
        });
        let note = notification(&std::mem::take(&mut state.finished_background));
        let Some(thread) = state.thread.as_ref() else {
            return;
        };
        let Some(app_thread) = thread.app_thread_id.clone() else {
            return;
        };
        let held = Arc::clone(&self.wake);
        let native = turn.to_owned();
        let current = Arc::new(move || {
            held.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .is_some_and(|wake| wake.native == native)
        });
        let held = Arc::clone(&self.wake);
        let native = turn.to_owned();
        let retire = Arc::new(move || {
            let mut held = held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if held.as_ref().is_some_and(|wake| wake.native == native) {
                *held = None;
            }
        });
        self.instance.host.continuations.offer(ContinuationRequest {
            delivery: ContinuationDelivery::Buffered,
            thread_id: app_thread,
            provider_thread_id: thread.id.clone(),
            driver: state.driver.clone(),
            detail: None,
            notification: note.map(Box::new),
            current,
            retire,
        });
    }

    /// What belongs to the running turn.
    fn of_turn(
        self: &Arc<Self>,
        state: &mut State,
        turn: &mut Turn,
        method: &str,
        params: &Value,
        item: Option<Item>,
    ) -> Result<(), String> {
        const INVALID: &str = "Invalid Muse protocol response";
        let invalid = |_| INVALID.to_owned();
        if let Some(named) = params["turnId"].as_str()
            && !turn.owns(named)
            && !turn.compact
        {
            return Ok(());
        }
        match method {
            _ if ITEM_EVENTS.contains(&method) => {
                let Some(mut item) = item else {
                    return Ok(());
                };
                if item.turn_id.as_deref().is_some_and(|it| {
                    !it.is_empty() && !turn.owns(it) && !(turn.compact && item.kind == "compaction")
                }) {
                    return Ok(());
                }
                if let Some(previous) = turn.items.get(&item.item_id) {
                    if previous.revision >= item.revision {
                        return Ok(());
                    }
                    if previous.kind == item.kind
                        && (item.tool.is_none() || item.tool == previous.tool)
                        && crate::presentation::is_command(previous)
                    {
                        item.tool = item.tool.or_else(|| previous.tool.clone());
                        item.args = item.args.or_else(|| previous.args.clone());
                    }
                }
                if method == "item/started" && MODEL_OUTPUT.contains(&item.kind.as_str()) {
                    state.settle_retries(turn, ItemStatus::Completed);
                }
                turn.items.insert(item.item_id.clone(), item.clone());
                turn.dirty.shift_remove(&item.item_id);
                state.publish_item(turn, &item, None);
                if turn.compact && item.kind == "compaction" && item.status != "inProgress" {
                    let status = match item.status.as_str() {
                        "completed"
                            if item
                                .outcome
                                .as_deref()
                                .is_none_or(|it| it.is_empty() || it == "compacted") =>
                        {
                            "completed"
                        }
                        "cancelled" => "cancelled",
                        _ => "failed",
                    };
                    let detail = item.failure_reason.as_deref().or(item.reason.as_deref());
                    state.finish(turn, &End::new(status, detail));
                }
            }
            "item/delta" => {
                let (Some(id), Some(delta)) = (params["itemId"].as_str(), params["delta"].as_str())
                else {
                    return Err(INVALID.to_owned());
                };
                let Some(item) = turn.items.get_mut(id) else {
                    return Ok(());
                };
                if item.status != "inProgress" {
                    return Ok(());
                }
                let field = params["field"].as_str().unwrap_or("text");
                if field == "text" {
                    item.text.get_or_insert_default().push_str(delta);
                } else if field == "output" || field == "visibleOutput" {
                    item.visible_output.get_or_insert_default().push_str(delta);
                } else if let Some(index) = field
                    .strip_prefix("summary.")
                    .and_then(|it| it.parse::<usize>().ok())
                    .filter(|it| *it < 100)
                {
                    let summary = item.summary.get_or_insert_default();
                    if summary.len() <= index {
                        summary.resize(index + 1, String::new());
                    }
                    summary[index].push_str(delta);
                } else {
                    return Ok(());
                }
                turn.dirty.insert(id.to_owned());
                if !turn.flush_scheduled {
                    turn.flush_scheduled = true;
                    let inbox = state.inbox.clone();
                    let clock = Arc::clone(&state.env.clock);
                    let turn = turn.native.clone();
                    let ended = self.ended.clone();
                    tokio::spawn(async move {
                        tokio::select! {
                            () = ended.cancelled() => {}
                            () = clock.sleep(FLUSH) => {
                                let _ = inbox.send(Inbox::Flush { turn });
                            }
                        }
                    });
                }
            }
            "turn/completed" => {
                if turn.compact {
                    return Ok(());
                }
                let result: protocol::TurnCompleted = protocol::decode(params).map_err(invalid)?;
                // A joined turn that ends does not end this one.
                if result.turn_id != turn.native {
                    return Ok(());
                }
                if let Some(usage) = result.usage {
                    let subagents = turn.launched_subagents();
                    let input = turn
                        .record
                        .get("turnTokenUsage")
                        .and_then(|it| it["inputTokens"].as_u64())
                        .unwrap_or(usage.input_tokens);
                    let mut total = json!({
                        "usageScope": "main_agent",
                        "usageStatus": "complete",
                        "hasSubagents": subagents,
                        "inputTokens": input,
                        "outputTokens": usage.output_tokens,
                        "cachedInputTokens": usage.cache_read_tokens.unwrap_or(usage.cached_tokens),
                        "reasoningTokens": usage.reasoning_tokens,
                    });
                    if let Some(written) = usage.cache_write_tokens {
                        total["cacheCreationTokens"] = written.into();
                    }
                    turn.record.insert("turnTokenUsage".to_owned(), total);
                }
                let status = match result.terminal.as_str() {
                    "completed" => "completed",
                    "cancelled" if turn.interrupted => "interrupted",
                    "cancelled" => "cancelled",
                    _ => "failed",
                };
                let detail = result
                    .error
                    .as_ref()
                    .map(|it| it.message.as_str())
                    .or(result.reason.as_deref());
                let quota = result
                    .error
                    .as_ref()
                    .and_then(|it| it.quota.as_ref())
                    .map(|it| it.resets_at_ms);
                state.finish(
                    turn,
                    &End {
                        quota_resets_at_ms: quota,
                        ..End::new(status, detail)
                    },
                );
            }
            "approval/requested"
            | "approval/updated"
            | "approval/resolved"
            | "userInput/requested"
            | "userInput/settled" => {
                state
                    .request_notification(self, method, params, Some(turn))
                    .map_err(invalid)?;
            }
            "session/tokenUsage" => {
                let event: protocol::TokenUsageEvent = protocol::decode(params).map_err(invalid)?;
                state.token_usage(turn, &event);
            }
            "session/todoListChanged" => {
                let todo: protocol::TodoList = protocol::decode(params).map_err(invalid)?;
                state.todo_list(turn, &todo);
            }
            "turn/retryScheduled" | "turn/modelRetryScheduled" => {
                let retry: protocol::RetryScheduled = protocol::decode(params).map_err(invalid)?;
                state.retry_scheduled(turn, method, retry);
            }
            _ => {}
        }
        Ok(())
    }
}

impl State {
    fn context_usage(&mut self, params: &Value) -> Result<(), String> {
        let usage: protocol::ContextUsage = protocol::decode(params)?;
        let current = self
            .running()
            .map(|turn| &turn.record)
            .or(self.last_turn.as_ref());
        let before = current.and_then(|record| record.get("tokenUsage"));
        let mut tokens = before.cloned().unwrap_or_else(|| json!({}));
        tokens["usedTokens"] = usage.used_tokens.into();
        let max = usage
            .window_tokens
            .or_else(|| before.and_then(|it| it["maxTokens"].as_u64()));
        if let Some(max) = max {
            tokens["maxTokens"] = max.into();
        }
        tokens["updatedAt"] = json!(self.now());
        self.thread_changed(json!({ "contextUsage": tokens }));
        if let Some(mut turn) = self.take_active() {
            turn.record.insert("tokenUsage".to_owned(), tokens);
            self.turn_updated(None, &turn.record);
            self.put_turn(turn);
        } else if let Some(mut record) = self.last_turn.take() {
            record.insert("tokenUsage".to_owned(), tokens);
            self.turn_updated(None, &record);
            self.last_turn = Some(record);
        }
        Ok(())
    }

    /// Counts of one call of the model; the turn's end has the whole.
    fn token_usage(&mut self, turn: &mut Turn, event: &protocol::TokenUsageEvent) {
        self.settle_retries(turn, ItemStatus::Completed);
        let previous = turn.record.get("turnTokenUsage").cloned();
        let before = |key: &str| previous.as_ref().and_then(|it| it[key].as_u64());
        let usage = &event.usage;
        let cached = usage.cache_read_tokens.unwrap_or(usage.cached_tokens);
        let context = self
            .thread
            .as_ref()
            .and_then(|thread| json!(thread)["contextUsage"].as_object().cloned());
        if let Some(context) = context {
            let mut tokens = turn
                .record
                .get("tokenUsage")
                .cloned()
                .unwrap_or_else(|| json!({}));
            tokens["usedTokens"] = context["usedTokens"].clone();
            tokens["inputTokens"] = usage.input_tokens.into();
            tokens["outputTokens"] = usage.output_tokens.into();
            tokens["cachedInputTokens"] = cached.into();
            tokens["reasoningOutputTokens"] = usage.reasoning_tokens.into();
            tokens["updatedAt"] = json!(self.now());
            turn.record.insert("tokenUsage".to_owned(), tokens);
        }
        let mut total = json!({
            "usageScope": "main_agent",
            "usageStatus": "partial",
            "hasSubagents": turn.launched_subagents(),
            "inputTokens": before("inputTokens").unwrap_or(0) + event.prompt_tokens,
            "outputTokens": before("outputTokens").unwrap_or(0) + usage.output_tokens,
            "cachedInputTokens": before("cachedInputTokens").unwrap_or(0) + cached,
            "reasoningTokens": before("reasoningTokens").unwrap_or(0) + usage.reasoning_tokens,
        });
        if usage.cache_write_tokens.is_some() || before("cacheCreationTokens").is_some() {
            total["cacheCreationTokens"] = (before("cacheCreationTokens").unwrap_or(0)
                + usage.cache_write_tokens.unwrap_or(0))
            .into();
        }
        turn.record.insert("turnTokenUsage".to_owned(), total);
        self.turn_updated(None, &turn.record);
    }

    fn todo_list(&mut self, turn: &mut Turn, todo: &protocol::TodoList) {
        let steps: Vec<Value> = todo
            .items
            .iter()
            .map(|item| (talia_prims::js::trim(&item.text), item.status.as_str()))
            .filter(|(text, status)| !text.is_empty() && *status != "cancelled")
            .enumerate()
            .map(|(index, (text, status))| {
                let status = match status {
                    "completed" => "completed",
                    "inProgress" => "running",
                    _ => "pending",
                };
                json!({
                    "id": format!("{}:todo:{index}", turn.native),
                    "text": text,
                    "status": status,
                })
            })
            .collect();
        let time = self.now();
        let base = self.base(turn, "todo", time);
        let plan = turn
            .todo_plan
            .get_or_insert_with(|| {
                talia_prims::ids::plan(
                    turn.thread.as_str(),
                    self.driver.as_str(),
                    Some(turn.run.as_str()),
                    &self.env.uuids.v4(),
                )
            })
            .clone();
        let done = steps.iter().all(|step| step["status"] == "completed");
        let record = json!({
            "id": plan,
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": base.node,
            "kind": "todo_list",
            "status": if done { "completed" } else { "active" },
            "steps": steps,
        });
        if let Some(record) = self.read(record) {
            self.emit(talia_provider::AdapterEvent::PlanUpdated(record));
        }
        self.node(json!({
            "id": base.node,
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": turn.root_node,
            "rootNodeId": turn.root_node,
            "kind": "todo_list",
            "status": "completed",
            "countsForRun": false,
            "providerThreadId": turn.provider_thread,
            "providerTurnId": turn.id,
            "nativeItemRef": null,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": base.started,
            "completedAt": time,
        }));
        let mut row = base.fields;
        for (name, value) in [
            ("nativeItemRef", Value::Null),
            ("type", "todo_list".into()),
            ("status", "completed".into()),
            ("title", Value::Null),
            ("completedAt", json!(time)),
            ("planId", plan.into()),
            ("steps", steps.into()),
        ] {
            row.insert(name.to_owned(), value);
        }
        self.item(Value::Object(row));
    }

    fn retry_scheduled(&mut self, turn: &mut Turn, method: &str, retry: protocol::RetryScheduled) {
        let cause = retry.reason.filter(|it| !it.is_empty()).unwrap_or_else(|| {
            let what = retry
                .http_status
                .map(|status| format!("HTTP {status}"))
                .or_else(|| retry.error_kind.clone());
            match what.filter(|it| !it.is_empty()) {
                Some(what) => format!("Model request failed ({what})"),
                None => "Model request failed".to_owned(),
            }
        });
        // The first retry of a chain opens a row; its later tries update it.
        let index = (retry.attempt > 1)
            .then(|| turn.retries.iter().rposition(|row| row.method == method))
            .flatten();
        let native = index.map_or_else(
            || format!("retry:{}", retry.source_range.first.id),
            |index| turn.retries[index].native.clone(),
        );
        // Muse counts the first request as a try; talia counts retries.
        #[allow(clippy::cast_possible_truncation)]
        let delay = retry.retry_delay_ms.max(0.0) as i64;
        let Ok(made) = serde_json::from_value::<ProviderRetry>(json!({
            "attempt": retry.attempt,
            "maxAttempts": retry.max_attempts.saturating_sub(1).max(1),
            "retryDelayMs": delay,
        })) else {
            return;
        };
        let row = Retry {
            method: method.to_owned(),
            native,
            retry: made,
            cause,
            code: retry.error_kind,
            running: true,
        };
        let index = match index {
            Some(index) => {
                turn.retries[index] = row;
                index
            }
            None => {
                turn.retries.push(row);
                turn.retries.len() - 1
            }
        };
        self.retry_row(turn, index, ItemStatus::Running);
    }
}
