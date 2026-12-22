//! What Pi writes, one record at a time (`handleSessionEvent`), and the end of
//! its process.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::*;
use talia_provider::failure::{FailureInput, provider_failure};
use talia_provider::{AdapterError, AdapterEvent, SteerStatus};

use super::finalize::{count, message_usage};
use super::items::{Of, Phase, stream_id};
use super::{Compaction, Kind, Prompt, Retrying, Shared, State, Turn, record};
use crate::rpc::{Events, RpcError};
use crate::tool_items::content_text;

const SHORT: Duration = Duration::from_secs(2);
const FLUSH: Duration = Duration::from_millis(50);
const PROBE_ATTEMPTS: u64 = 3;
const PROBE_RETRY: Duration = Duration::from_millis(100);
/// How much of a streamed call is looked through for something to show.
const SCAN_LIMIT: usize = 2048;
const MAX_STATUSES: usize = 32;
const MAX_STATUS_KEY: usize = 256;
const MAX_STATUS_TEXT: i64 = 4096;
const COMPACTING_REJECTION: &str = "Cannot submit a prompt while compaction is in progress";
const UNSOLICITED: &str = "Pi started agent work outside an active T3 turn. The session was stopped to prevent invisible tool execution.";

/// Reads what one Pi writes, until it ends or the session does.
pub(super) fn spawn(shared: Arc<Shared>, generation: u64, mut events: Events) {
    let ended = shared.ended.clone();
    tokio::spawn(async move {
        let run = async {
            loop {
                match events.recv().await {
                    Some(Ok(event)) => shared.handle(generation, &event).await,
                    Some(Err(error)) => break error,
                    None => break RpcError::new("read", "pi process closed stdout"),
                }
            }
        };
        tokio::select! {
            () = ended.cancelled() => {}
            () = async {
                let error = run.await;
                shared.failed(generation, error).await;
            } => {}
        }
    });
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// A number Pi reports, cut to a whole one.
fn number(value: &Value, key: &str) -> Option<i64> {
    let number = value.get(key)?.as_f64().filter(|it| it.is_finite())?;
    #[allow(clippy::cast_possible_truncation)]
    Some(number as i64)
}

fn error_text(message: &str, class: FailureClass, retryable: Option<bool>) -> ProviderFailure {
    provider_failure(FailureInput {
        message: Some(message),
        class: Some(class),
        retryable,
        ..FailureInput::default()
    })
}

/// `piExtensionDisplayName`.
fn extension_name(path: Option<&str>) -> String {
    let path = path.unwrap_or_default().replace('\\', "/");
    let mut segments = path.split('/').filter(|it| !it.is_empty()).rev();
    let file = segments.next().unwrap_or_default();
    let mut name = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    // Pi loads a directory extension from its index file; the folder names it.
    if name == "index" {
        name = segments.next().unwrap_or(name);
    }
    if name.is_empty() {
        "Pi extension".to_owned()
    } else {
        name.to_owned()
    }
}

/// An extension's status line without what a terminal would make of it.
fn plain_status(raw: &str) -> String {
    regex!(
        ESCAPES,
        r"(?:\x{1B}\][\s\S]*?(?:\x{07}|\x{1B}\x{5C}|\x{9C}))|[\x{1B}\x{9B}][\[\]()#;?]*(?:[0-9]{1,4}(?:[;:][0-9]{0,4})*)?[0-9A-PR-TZcf-nq-uy=><~]"
    );
    let raw = talia_prims::js::slice(raw, 0, Some(MAX_STATUS_TEXT * 4));
    let plain: String = ESCAPES
        .replace_all(&raw, "")
        .chars()
        .map(|it| if it.is_control() { ' ' } else { it })
        .collect();
    talia_prims::js::slice(talia_prims::js::trim(&plain), 0, Some(MAX_STATUS_TEXT)).into_owned()
}

impl State {
    fn turn_mut(&mut self) -> Option<&mut Turn> {
        self.thread.as_mut().and_then(|thread| thread.turn.as_mut())
    }

    /// Something said outside an answer: on the running turn, or else on the
    /// one that ended last, whose run takes nothing more.
    pub(super) fn late_notice(&mut self, kind: &str, message: &str, level: &str) {
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        let settled = thread.turn.is_none();
        let origin = thread.settled.clone().filter(|_| settled);
        self.on_turn(origin.as_ref(), |state, turn| {
            let native = format!("{kind}:{}:{}", turn.id, turn.next_ordinal);
            state.notice(turn, &native, message, level, settled);
        });
    }

    /// `updateExtensionStatus`: the lines extensions keep on screen.
    fn extension_status(&mut self, event: &Value) {
        if self.closed || self.stop_requested || self.unsolicited {
            return;
        }
        let session = json!(self.session);
        if session["status"] == "stopped" {
            return;
        }
        let Some(key) = text(event, "statusKey") else {
            return;
        };
        if talia_prims::js::trim(key).is_empty() || talia_prims::js::utf16_len(key) > MAX_STATUS_KEY
        {
            return;
        }
        let shown = match event.get("statusText") {
            None => String::new(),
            Some(Value::String(raw)) => plain_status(raw),
            Some(_) => return,
        };
        let mut statuses = session["extensionStatuses"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let index = statuses.iter().position(|it| it["key"] == key);
        match index {
            None if shown.is_empty() || statuses.len() >= MAX_STATUSES => return,
            Some(index) if statuses[index]["text"] == shown.as_str() => return,
            None => statuses.push(json!({ "key": key, "text": shown })),
            Some(index) if shown.is_empty() => {
                statuses.remove(index);
            }
            Some(index) => statuses[index] = json!({ "key": key, "text": shown }),
        }
        self.session_changed(json!({ "extensionStatuses": statuses }));
    }

    /// The file Pi says it writes to now: an extension can move it.
    pub(super) fn adopt_file(&mut self, cwd: &str, live: &Value) {
        let Some(file) = text(live, "sessionFile") else {
            return;
        };
        let file = talia_claude::launch::resolve(Some(cwd), file)
            .display()
            .to_string();
        let previous = self.native_file().map(str::to_owned);
        if previous.as_deref() == Some(file.as_str()) {
            return;
        }
        let reference = self.native_ref(&file, "strong");
        let Some(thread) = self.thread.as_mut() else {
            return;
        };
        if let Some(previous) = previous {
            thread.superseded.insert(previous);
        }
        thread.superseded.remove(&file);
        if let Some(changed) = super::patched(
            &self.driver,
            &thread.record,
            json!({ "nativeThreadRef": reference }),
        ) {
            thread.record = changed;
            self.last_file = Some(file);
        }
    }
}

impl Shared {
    /// Writes a prompt, or holds it while Pi compacts.
    pub(super) fn send_prompt(
        &self,
        state: &mut State,
        mut prompt: Prompt,
    ) -> Result<(), RpcError> {
        if state.compacting {
            state.held.push(prompt);
            return Ok(());
        }
        let id = format!("t3-prompt-{}", state.next_prompt);
        state.next_prompt += 1;
        let mut record = prompt.record.clone();
        record["id"] = id.as_str().into();
        self.connection().send(&record)?;
        prompt.id = id;
        state.awaiting.push(prompt);
        Ok(())
    }

    async fn handle(self: &Arc<Self>, generation: u64, event: &Value) {
        let mut state = self.state.lock().await;
        if state.generation != generation || state.closed {
            return;
        }
        let kind = text(event, "type").unwrap_or_default();
        if kind == "compaction_start" {
            state.compacting = true;
        }
        if kind == "compaction_end" {
            state.compacting = false;
            state.rejected_held = 0;
            // Sent before the end is handled, so that Pi has the prompt before
            // it is asked whether it is idle. Those of a turn that is over or
            // stopping are dropped.
            for held in std::mem::take(&mut state.held) {
                let wanted = state
                    .turn()
                    .is_some_and(|turn| turn.id == held.turn && !turn.interrupted);
                if !wanted || state.stop_requested {
                    continue;
                }
                let turn = held.turn.clone();
                if self.send_prompt(&mut state, held).is_ok() {
                    state.released = Some(turn);
                }
            }
        }
        self.dispatch(&mut state, kind, event).await;
        state.released = None;
    }

    pub(super) async fn dispatch(self: &Arc<Self>, state: &mut State, kind: &str, event: &Value) {
        let status = kind == "extension_ui_request" && text(event, "method") == Some("setStatus");
        // A status line belongs to the session at once.
        if !status && self.buffer(state, kind, event) {
            return;
        }
        match kind {
            "extension_ui_request" if text(event, "method") == Some("setStatus") => {
                // Pi's own extension for background compaction, which is not here.
                if text(event, "statusKey") != Some("t3-compaction-point") {
                    state.extension_status(event);
                }
            }
            "extension_ui_request" => self.ui_request(state, event),
            "agent_start" => self.agent_start(state, event).await,
            "message_start" => Self::message_start(state, event),
            "message_update" => self.message_update(state, event),
            "message_end" => Self::message_end(state, event),
            "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
                let phase = match kind {
                    "tool_execution_start" => Phase::Start,
                    "tool_execution_update" => Phase::Update,
                    _ => Phase::End,
                };
                // A call that runs goes on in the turn it began in.
                let origin = state
                    .origin_of(&event["toolCallId"])
                    .filter(|_| phase != Phase::Start);
                state.on_turn(origin.as_ref(), |state, turn| {
                    if phase == Phase::Start {
                        turn.saw_activity = true;
                    }
                    state.tool_item(turn, event, phase);
                });
            }
            "compaction_start" => Self::compaction_start(state),
            "compaction_end" => self.compaction_end(state, event),
            "auto_retry_start" => Self::retry_start(state, event),
            "auto_retry_end" => Self::retry_end(state, event),
            "extension_error" => Self::extension_error(state, event),
            "t3.flush_extension_errors" => {
                for error in std::mem::take(&mut state.out_of_turn_errors) {
                    Self::extension_error(state, &error);
                }
            }
            "agent_settled" => self.agent_settled(state, event).await,
            "response" => self.response(state, event).await,
            "t3.rollback_barrier" => {
                if let Some(passed) = state.barrier.take() {
                    // The rollback gave up: nobody waits.
                    let _ = passed.send(());
                }
            }
            "t3.flush" => Self::flush(state, event),
            "t3.ui_request_expired" => {
                let pending = text(event, "requestId")
                    .and_then(|id| RuntimeRequestId::try_from(id.to_owned()).ok())
                    .and_then(|id| state.prompts.shift_remove(&id));
                if let Some(pending) = pending {
                    self.cancel_prompt(state, pending);
                }
            }
            "t3.settle_probe" => self.settle_probe(state, event).await,
            _ => {}
        }
        self.time_wake_holds(state);
    }

    async fn agent_start(self: &Arc<Self>, state: &mut State, event: &Value) {
        if let Some(turn) = state.turn_mut() {
            turn.saw_activity = true;
            turn.native_aborted = false;
            turn.settle_generation += 1;
            return;
        }
        if self.begin_wake(state, event).await {
            return;
        }
        state.unsolicited = true;
        state.session_status("error", Some(UNSOLICITED));
        self.connection().terminate().await;
    }

    fn message_start(state: &mut State, event: &Value) {
        let role = text(&event["message"], "role");
        let Some(turn) = state.turn_mut() else {
            return;
        };
        if role == Some("assistant") {
            turn.saw_activity = true;
            turn.message += 1;
        }
        if role != Some("user") {
            return;
        }
        let read = turn.unread_steers.pop_front();
        if let (Some(read), Some(turn)) = (read, state.turn()) {
            state.steer(turn, read, SteerStatus::Completed, true);
        }
    }

    fn message_update(&self, state: &mut State, event: &Value) {
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        turn.saw_activity = true;
        // Pi ends a retry only after the message; output is the recovery.
        if let Some(retrying) = turn.retrying.take() {
            state.retry_row(&turn, &retrying, ItemStatus::Completed);
        }
        Self::live_usage(state, &mut turn, &event["usage"]);
        let delta = &event["assistantMessageEvent"];
        let kind = text(delta, "type").unwrap_or_default();
        let index = number(delta, "contentIndex")
            .and_then(|it| u64::try_from(it).ok())
            .unwrap_or(0);
        match kind {
            "text_start" | "thinking_start" => {
                // A block started again after a reconnect drops what it had.
                let native = stream_id(&turn, index);
                if let Some(item) = turn.streams.get_mut(&native)
                    && !item.completed
                {
                    item.text.clear();
                }
            }
            "text_delta" | "thinking_delta" => {
                let native = state.stream(&mut turn, kind == "thinking_delta", index);
                if let Some(item) = turn.streams.get_mut(&native) {
                    item.text.push_str(text(delta, "delta").unwrap_or_default());
                    if !item.flush_scheduled && !item.completed {
                        item.flush_scheduled = true;
                        self.schedule_flush(&turn.id, native);
                    }
                }
            }
            "text_end" | "thinking_end" => {
                let native = state.stream(&mut turn, kind == "thinking_end", index);
                let whole = text(delta, "content").or_else(|| text(delta, "thinking"));
                state.complete_stream(&mut turn, &native, whole);
            }
            "toolcall_start" => {
                let call = text(delta, "id").filter(|it| !it.is_empty());
                let name = text(delta, "toolName").filter(|it| !it.is_empty());
                if let (Some(call), Some(name)) = (call, name)
                    && name != "subagent"
                {
                    let block = (call.to_owned(), name.to_owned(), String::new());
                    turn.stream_blocks.insert(index, block);
                    turn.streamed_tools.insert(call.to_owned(), name.to_owned());
                    let shown = json!({ "toolCallId": call, "toolName": name, "args": {} });
                    state.tool_item(&mut turn, &shown, Phase::Stream);
                }
            }
            "toolcall_delta" => Self::call_delta(state, &mut turn, index, delta),
            "toolcall_end" => {
                turn.stream_blocks.remove(&index);
            }
            _ => {}
        }
        state.put_turn(turn);
    }

    /// The arguments of a call as the model writes them: the path or command is
    /// shown as soon as it is whole.
    fn call_delta(state: &mut State, turn: &mut Turn, index: u64, delta: &Value) {
        let Some((call, name, json_so_far)) = turn.stream_blocks.get_mut(&index) else {
            return;
        };
        let chunk = text(delta, "delta").unwrap_or_default();
        json_so_far.push_str(chunk);
        let field = chunk
            .contains('"')
            .then(|| talia_claude_events::shared::streamed_field(json_so_far))
            .flatten();
        match field {
            Some(args) => {
                let shown = json!({ "toolCallId": call, "toolName": name, "args": args });
                turn.stream_blocks.remove(&index);
                state.tool_item(turn, &shown, Phase::Stream);
            }
            None if talia_prims::js::utf16_len(json_so_far) >= SCAN_LIMIT => {
                turn.stream_blocks.remove(&index);
            }
            None => {}
        }
    }

    fn schedule_flush(&self, turn: &ProviderTurnId, native: String) {
        let sleep = self.instance.host.env.clock.sleep(FLUSH);
        let inject = self.connection().injector();
        let turn = turn.to_string();
        tokio::spawn(async move {
            sleep.await;
            inject(json!({ "type": "t3.flush", "turn": turn, "item": native }));
        });
    }

    fn flush(state: &mut State, event: &Value) {
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        let native = text(event, "item").unwrap_or_default();
        if text(event, "turn") == Some(turn.id.as_str())
            && let Some(item) = turn.streams.get_mut(native)
        {
            item.flush_scheduled = false;
            // Some models send an empty block on a tool step; shown, it would
            // leave an empty message.
            if !item.completed && !talia_prims::js::trim(&item.text).is_empty() {
                state.stream_item(&mut turn, native, true);
            }
        }
        state.put_turn(turn);
    }

    /// `reportLiveUsage`.
    fn live_usage(state: &State, turn: &mut Turn, usage: &Value) {
        let used = count(&usage["totalTokens"]).filter(|used| *used > 0);
        if used.is_some() {
            turn.message_usage = Some(message_usage(usage));
        }
        let max = state.choices.context_window.filter(|max| *max > 0);
        let (Some(used), Some(max)) = (used, max) else {
            return;
        };
        if turn.live_used == Some(used) {
            return;
        }
        turn.live_used = Some(used);
        let mut tokens = Map::new();
        tokens.insert("usedTokens".to_owned(), used.into());
        tokens.insert("maxTokens".to_owned(), max.into());
        tokens.extend(turn.message_usage.clone().unwrap_or_default());
        tokens.insert("updatedAt".to_owned(), json!(state.now()));
        let mut fields = turn.record.clone();
        fields.insert("tokenUsage".to_owned(), Value::Object(tokens));
        if let Ok(record) = record::<ProviderTurn>(&state.driver, Value::Object(fields)) {
            state.emit(AdapterEvent::TurnUpdated {
                thread: Some(turn.thread.clone()),
                turn: Box::new(record),
                retained_requests: None,
            });
        }
    }

    fn message_end(state: &mut State, event: &Value) {
        let message = &event["message"];
        let role = text(message, "role");
        // What an extension sends to be displayed, shown whenever it comes.
        if role == Some("custom") && message["display"] == true {
            let shown = content_text(&message["content"]);
            if !shown.is_empty() {
                state.late_notice("custom", &shown, "info");
            }
            return;
        }
        if role != Some("assistant") {
            return;
        }
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        state.complete_streams(&mut turn);
        turn.stream_blocks.clear();
        if let (Some(provider), Some(model)) = (
            text(message, "provider").filter(|it| !it.is_empty()),
            text(message, "model").filter(|it| !it.is_empty()),
        ) {
            turn.reported_model = Some(format!("{provider}/{model}"));
        }
        let stop = text(message, "stopReason");
        if stop.is_some_and(|it| it != "toolUse") {
            let streamed: Vec<(String, String)> = turn
                .streamed_tools
                .iter()
                .map(|(call, name)| (call.clone(), name.clone()))
                .collect();
            for (call, name) in streamed {
                let end = json!({
                    "toolCallId": call,
                    "toolName": name,
                    "isError": true,
                    "aborted": stop == Some("aborted"),
                });
                state.tool_item(&mut turn, &end, Phase::End);
            }
        }
        if stop == Some("error") && turn.failure.is_none() {
            let said = text(message, "errorMessage").unwrap_or("Pi reported a model error.");
            turn.failure = Some(error_text(said, FailureClass::ProviderError, None));
        }
        let usage = &message["usage"];
        turn.usage.messages += 1;
        if let (Some(input), Some(output)) = (count(&usage["input"]), count(&usage["output"])) {
            turn.usage.counted += 1;
            turn.usage.input += input;
            turn.usage.cache_read += count(&usage["cacheRead"]).unwrap_or(0);
            turn.usage.cache_write += count(&usage["cacheWrite"]).unwrap_or(0);
            turn.usage.output += output;
        }
        state.put_turn(turn);
    }

    fn compaction_start(state: &mut State) {
        let now = state.now();
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        turn.settle_generation += 1;
        if let Some(open) = turn.compaction.take() {
            state.compaction_row(&mut turn, &open, "cancelled", Map::new());
        }
        let compaction = Compaction {
            native: format!("compaction:{}:{}", turn.id, turn.next_ordinal),
            started: now,
        };
        state.compaction_row(&mut turn, &compaction, "running", Map::new());
        turn.compaction = Some(compaction);
        state.put_turn(turn);
    }

    fn compaction_end(self: &Arc<Self>, state: &mut State, event: &Value) {
        let now = state.now();
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        let compaction = turn.compaction.take().unwrap_or_else(|| Compaction {
            native: format!("compaction:{}:{}", turn.id, turn.next_ordinal),
            started: now,
        });
        let aborted = event["aborted"] == true;
        turn.compaction_cancelled = aborted;
        let result = &event["result"];
        let mut details = Map::new();
        let status = if !result.is_null() {
            // Only a compaction that is tried again clears an overflow.
            if event["willRetry"] == true {
                turn.failure = None;
            }
            turn.compaction_after = count(&result["estimatedTokensAfter"]);
            if let Some(summary) = text(result, "summary") {
                details.insert("summary".to_owned(), summary.into());
            }
            if let Some(before) = count(&result["tokensBefore"]) {
                details.insert("beforeTokenCount".to_owned(), before.into());
            }
            if let Some(after) = turn.compaction_after {
                details.insert("afterTokenCount".to_owned(), after.into());
            }
            "completed"
        } else if aborted {
            "cancelled"
        } else {
            let said = text(event, "errorMessage").unwrap_or("Pi context compaction failed.");
            let said = talia_prims::js::slice(said, 0, Some(1_000));
            details.insert("summary".to_owned(), said.into_owned().into());
            "failed"
        };
        state.compaction_row(&mut turn, &compaction, status, details);
        if (turn.settle_when_idle || !turn.saw_activity)
            && state.released.as_ref() != Some(&turn.id)
        {
            self.probe(&turn, turn.settle_when_idle, 1, None);
        }
        state.put_turn(turn);
    }

    fn retry(
        state: &State,
        attempt: i64,
        max: Option<i64>,
        delay: Option<i64>,
    ) -> Option<ProviderRetry> {
        let retry = json!({ "attempt": attempt, "maxAttempts": max, "retryDelayMs": delay });
        state.read::<ProviderRetry>(retry).map(|it| *it)
    }

    fn retry_start(state: &mut State, event: &Value) {
        let now = state.now();
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        let attempt = number(event, "attempt").unwrap_or(1).max(1);
        let max = number(event, "maxAttempts").unwrap_or(attempt).max(attempt);
        let delay = number(event, "delayMs").unwrap_or(0).max(0);
        let said = text(event, "errorMessage").unwrap_or("Pi provider request failed.");
        if let Some(retry) = Self::retry(state, attempt, Some(max), Some(delay)) {
            let native = format!("terminal-failure:{}", turn.id);
            let (started, ordinal) = match &turn.retrying {
                Some(it) => (it.started, it.ordinal),
                None => (now, turn.ordinal(&native)),
            };
            let retrying = Retrying {
                retry,
                failure: error_text(said, FailureClass::ProviderError, Some(true)),
                started,
                ordinal,
            };
            state.retry_row(&turn, &retrying, ItemStatus::Running);
            turn.retrying = Some(retrying);
        }
        state.put_turn(turn);
    }

    fn retry_end(state: &mut State, event: &Value) {
        let now = state.now();
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        if event["success"] == true {
            // A retry that worked takes back the failure the settle would reuse.
            if let Some(mut retrying) = turn.retrying.take() {
                let mut retry = json!(retrying.retry);
                if let Some(attempt) = number(event, "attempt") {
                    retry["attempt"] = attempt.max(1).into();
                }
                if let Some(retry) = state.read::<ProviderRetry>(retry) {
                    retrying.retry = *retry;
                }
                state.retry_row(&turn, &retrying, ItemStatus::Completed);
            }
            turn.failure = None;
            state.put_turn(turn);
            return;
        }
        let said = text(event, "finalError").unwrap_or("Pi auto-retry failed.");
        let failure = error_text(said, FailureClass::ProviderError, Some(false));
        let attempt = number(event, "attempt").unwrap_or(1).max(1);
        let current = turn.retrying.take();
        let previous = current.as_ref().map(|it| json!(it.retry));
        let max = previous
            .as_ref()
            .and_then(|it| it["maxAttempts"].as_i64())
            .unwrap_or(attempt);
        let delay = previous.as_ref().and_then(|it| it["retryDelayMs"].as_i64());
        if let Some(retry) = Self::retry(state, attempt, Some(max), delay) {
            let native = format!("terminal-failure:{}", turn.id);
            let (started, ordinal) = match &current {
                Some(it) => (it.started, it.ordinal),
                None => (now, turn.ordinal(&native)),
            };
            let retrying = Retrying {
                retry,
                failure: failure.clone(),
                started,
                ordinal,
            };
            state.retry_row(&turn, &retrying, ItemStatus::Failed);
            turn.retrying = Some(retrying);
        }
        turn.failure = Some(failure);
        state.put_turn(turn);
    }

    fn extension_error(state: &mut State, event: &Value) {
        let now = state.now();
        let Some(mut turn) = state.take_turn() else {
            state.out_of_turn_errors.push(event.clone());
            return;
        };
        let native = format!("extension-error:{}:{}", turn.id, turn.next_ordinal);
        let name = extension_name(text(event, "extensionPath"));
        let during = text(event, "event").map_or_else(String::new, |it| format!(" during {it}"));
        let mut message = format!("{name} failed{during}.");
        let detail = talia_prims::js::trim(text(event, "error").unwrap_or_default());
        if !detail.is_empty() {
            message.push_str("\n\n");
            message.push_str(&talia_prims::js::slice(detail, 0, Some(2_000)));
        }
        let failure = error_text(&message, FailureClass::ProviderError, Some(false));
        let of = Of {
            native: &native,
            kind: "system",
            status: "failed",
            started: now,
            completed: Some(now),
            parent: None,
        };
        state.item_node(&turn, &of);
        state.error_row(&mut turn, &native, Some(&name), &failure);
        state.put_turn(turn);
    }

    async fn agent_settled(self: &Arc<Self>, state: &mut State, event: &Value) {
        let Some(turn) = state.turn_mut() else {
            return;
        };
        if turn.interrupted {
            let get = json!({ "type": "get_state" });
            if let Ok(live) = self.connection().request_within(get, SHORT).await {
                state.adopt_file(&self.cwd, &live);
            }
            self.finalize(state, true).await;
            return;
        }
        turn.native_aborted = event["aborted"] == true;
        turn.settle_when_idle = true;
        turn.settle_generation += 1;
        let (adopted, id) = (turn.adopted_wake, turn.id.clone());
        // The work that ended may be what Pi had started before the prompt.
        let unread = |it: &Prompt| it.turn == id && it.kind == Kind::TurnStart;
        if adopted && state.awaiting.iter().any(unread) {
            return;
        }
        if let Some(turn) = state.turn() {
            self.probe(turn, true, 1, None);
        }
    }

    /// Asks Pi whether it is idle; the answer goes through the queue, behind
    /// what Pi wrote before it.
    fn probe(&self, turn: &Turn, after_activity: bool, attempt: u64, delay: Option<Duration>) {
        let sleep = delay.map(|delay| self.instance.host.env.clock.sleep(delay));
        let connection = self.connection();
        let mut event = json!({
            "type": "t3.settle_probe",
            "providerTurnId": turn.id,
            "settleAfterAgentActivity": after_activity,
            "settleProbeGeneration": turn.settle_generation,
            "attempt": attempt,
        });
        tokio::spawn(async move {
            if let Some(sleep) = sleep {
                sleep.await;
            }
            let get = json!({ "type": "get_state" });
            match connection.request_within(get, SHORT).await {
                Ok(data) => event["data"] = data,
                Err(_) => event["probeFailed"] = true.into(),
            }
            connection.inject(event);
        });
    }

    async fn settle_probe(self: &Arc<Self>, state: &mut State, event: &Value) {
        let after = event["settleAfterAgentActivity"] == true;
        let attempt = event["attempt"].as_u64().unwrap_or(1).max(1);
        let Some(turn) = state.turn() else {
            return;
        };
        if text(event, "providerTurnId") != Some(turn.id.as_str())
            || event["settleProbeGeneration"].as_u64() != Some(turn.settle_generation)
            || (!after && turn.saw_activity)
            || turn.compaction.is_some()
        {
            return;
        }
        let waiting = turn.manual_compaction
            || state
                .compactions_awaiting
                .iter()
                .any(|(it, _)| *it == turn.id)
            || state.awaiting.iter().any(|it| it.turn == turn.id);
        if waiting {
            if let Some(turn) = state.turn_mut() {
                turn.settle_when_idle = true;
            }
            return;
        }
        if event["probeFailed"] == true {
            if !after {
                self.finalize(state, true).await;
            } else if attempt < PROBE_ATTEMPTS {
                self.probe(turn, true, attempt + 1, Some(PROBE_RETRY));
            } else {
                state.stop_requested = true;
                self.connection().terminate().await;
            }
            return;
        }
        let data = &event["data"];
        if data["isStreaming"] == true
            || data["isCompacting"] == true
            || data["pendingMessageCount"].as_f64().unwrap_or(0.0) != 0.0
        {
            return;
        }
        state.adopt_file(&self.cwd, data);
        if let Some(turn) = state.turn_mut() {
            turn.settle_when_idle = false;
        }
        self.finalize(state, true).await;
    }

    async fn response(self: &Arc<Self>, state: &mut State, event: &Value) {
        let command = text(event, "command").unwrap_or_default();
        if command == "compact" {
            self.compact_response(state, event).await;
            return;
        }
        let index = match (command, text(event, "id")) {
            ("prompt", None) => (!state.awaiting.is_empty()).then_some(0),
            ("prompt", Some(id)) => state.awaiting.iter().position(|it| it.id == id),
            _ => None,
        };
        let prompt = index.map(|index| state.awaiting.remove(index));
        if prompt.is_some() && state.awaiting.is_empty() {
            self.drained.notify_waiters();
        }
        let ours = prompt
            .as_ref()
            .is_some_and(|prompt| state.turn().is_some_and(|turn| turn.id == prompt.turn));
        let succeeded = event["success"] == true;
        let failed = event["success"] == false;
        let said = text(event, "error");
        if failed
            && state.compacting
            && said.is_some_and(|it| it.starts_with(COMPACTING_REJECTION))
            && ours
            && let Some(prompt) = prompt.clone()
        {
            let at = state.rejected_held.min(state.held.len());
            state.held.insert(at, prompt);
            state.rejected_held += 1;
            return;
        }
        let disposition = text(&event["data"], "disposition");
        let kind = prompt.as_ref().map(|it| it.kind);
        // A wake runs without the turn's input, and an extension can answer a
        // prompt itself.
        if succeeded
            && ours
            && disposition != Some("handled")
            && let Some(turn) = state.turn_mut()
        {
            turn.has_model_prompt = true;
            let steer = prompt.as_ref().and_then(|it| it.steer.as_ref());
            if let Some(steer) = turn.steers.iter().find(|it| Some(&it.message_id) == steer) {
                turn.last_steer = Some(steer.clone());
            }
        }
        if succeeded
            && ours
            && disposition == Some("handled")
            && kind == Some(Kind::TurnStart)
            && let Some(turn) = state.turn_mut()
        {
            turn.may_be_command_only = true;
        }
        // Consumed input may be followed by no `agent_settled`.
        let consumed = ours
            && state.turn().is_some_and(|turn| {
                (turn.settle_when_idle || (turn.may_be_command_only && !turn.saw_activity))
                    && !state.awaiting.iter().any(|it| it.turn == turn.id)
            });
        // A prompt that took over Pi's own work is over with it, or at once.
        let taken_over = ours
            && kind == Some(Kind::TurnStart)
            && state.turn().is_some_and(|turn| {
                turn.adopted_wake && (turn.settle_when_idle || turn.may_be_command_only)
            });
        if succeeded {
            let steer = prompt.and_then(|it| it.steer);
            if let Some(message) = steer
                && ours
                && disposition == Some("queued")
            {
                if let Some(turn) = state.turn_mut() {
                    turn.unread_steers.push_back(message.clone());
                }
                if let Some(turn) = state.turn() {
                    state.steer(turn, message, SteerStatus::Pending, false);
                }
            }
            if (consumed || taken_over)
                && let Some(turn) = state.turn()
            {
                self.probe(turn, turn.adopted_wake || turn.settle_when_idle, 1, None);
            }
            return;
        }
        if !failed {
            return;
        }
        if kind == Some(Kind::Steer) || command == "steer" {
            // A rejected steer refuses only that message; the turn goes on.
            tracing::warn!("Pi rejected a steer message");
            if consumed && let Some(turn) = state.turn() {
                self.probe(turn, turn.settle_when_idle, 1, None);
            }
            return;
        }
        let ends =
            (command == "prompt" && kind == Some(Kind::TurnStart) && ours) || command == "parse";
        if ends && let Some(turn) = state.turn_mut() {
            let said = said.unwrap_or("Pi rejected the prompt.");
            let failure = error_text(said, FailureClass::ProviderError, None);
            // Pi's own work goes on in the turn, which fails when that is over.
            if turn.adopted_wake && command == "prompt" {
                turn.rejected = Some(failure);
                turn.settle_when_idle = true;
                if let Some(turn) = state.turn() {
                    self.probe(turn, true, 1, None);
                }
                return;
            }
            turn.failure = Some(failure);
            self.finalize(state, true).await;
        }
    }

    async fn compact_response(self: &Arc<Self>, state: &mut State, event: &Value) {
        let asked =
            (!state.compactions_awaiting.is_empty()).then(|| state.compactions_awaiting.remove(0));
        let ours = asked
            .as_ref()
            .is_some_and(|(id, _)| state.turn().is_some_and(|turn| turn.id == *id));
        if !ours {
            return;
        }
        let Some(turn) = state.turn_mut() else {
            return;
        };
        turn.manual_compaction = false;
        let idle = turn.settle_when_idle || (turn.may_be_command_only && !turn.saw_activity);
        let after = turn.settle_when_idle;
        if event["success"] == true {
            if idle && let Some(turn) = state.turn() {
                self.probe(turn, after, 1, None);
            }
            return;
        }
        if event["success"] != false || turn.compaction.is_some() {
            return;
        }
        if asked.is_some_and(|(_, kind)| kind == Kind::Steer) {
            tracing::warn!("Pi rejected a compact steer");
            if idle && let Some(turn) = state.turn() {
                self.probe(turn, after, 1, None);
            }
            return;
        }
        if !turn.compaction_cancelled {
            let said = text(event, "error").unwrap_or("Pi compact failed.");
            turn.failure = Some(error_text(said, FailureClass::ProviderError, None));
            self.finalize(state, true).await;
            return;
        }
        if !turn.saw_activity
            && let Some(turn) = state.turn()
        {
            self.probe(turn, false, 1, None);
        }
    }

    /// Pi is gone.
    async fn failed(self: &Arc<Self>, generation: u64, error: RpcError) {
        // A start or a switch of session that fails may replace this Pi.
        drop(self.lifecycle.lock().await);
        let mut activating = self.activating.subscribe();
        let _ = activating.wait_for(|activating| !activating).await;
        let mut state = self.state.lock().await;
        if state.generation != generation || state.closed {
            return;
        }
        // Pi ending with nothing in flight is an idle exit, not a failure.
        let idle = state.turn().is_none()
            && state.wake.is_none()
            && state.open_tools.is_empty()
            && state.subagents.idle()
            && state.prompts.is_empty()
            && !state.compacting
            && state.awaiting.is_empty();
        state.closed = true;
        state.barrier = None;
        state.open_tools.clear();
        state.subagents = Default::default();
        self.drop_wake(&mut state);
        let interrupted = state.turn().is_some_and(|turn| turn.interrupted);
        if let Some(turn) = state.turn_mut() {
            turn.failure = (!interrupted).then(|| {
                provider_failure(FailureInput {
                    cause: Some(&error),
                    message: Some("Pi process exited unexpectedly."),
                    class: Some(FailureClass::TransportError),
                    ..FailureInput::default()
                })
            });
            self.finalize(&mut state, false).await;
        } else {
            self.cancel_prompts(&mut state).await;
        }
        self.drained.notify_waiters();
        if state.unsolicited {
            state.session_status("error", Some(UNSOLICITED));
        } else if state.stop_requested || idle {
            state.session_status("stopped", None);
        } else {
            let said = if interrupted {
                "Pi process was stopped."
            } else {
                "Pi process exited unexpectedly."
            };
            state.session_status("error", Some(said));
            if let Some(out) = &state.out {
                let _ = out.send(Err(AdapterError::EventStream {
                    driver: self.driver().clone(),
                    session: self.session_id.clone(),
                    detached_thread: None,
                    raised_by_server: false,
                    cause: Some(Arc::new(error)),
                }));
            }
        }
        state.out = None;
    }
}
