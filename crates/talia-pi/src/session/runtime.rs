//! The session as the orchestrator uses it: turns, steering, Stop and answers.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use talia_claude::prompt::{attachment_path, sniff_image, text_with_attachments};
use talia_contracts::ChatAttachment;
use talia_model::*;
use talia_provider::{
    AdapterError, AdapterEvent, EnsureThread, ForkThread, InterruptTurn, RequestResponse,
    ResumeThread, RollbackTarget, RollbackThread, SessionFeatures, SessionRuntime, StartTurn,
    SteerTurn, ThreadSnapshot,
};

use super::{Kind, Prompt, Shared, State, Turn, Usage, record};
use crate::commands::parse_compact;

const SHORT: Duration = Duration::from_secs(2);
/// Pi keeps a warm prompt cache for this long, so an idle session stays.
const IDLE_MS: u64 = 30 * 60_000;

pub(super) struct Session {
    shared: Arc<Shared>,
    opened: ProviderSession,
}

impl Session {
    pub(super) fn new(shared: Arc<Shared>, opened: ProviderSession) -> Self {
        Self { shared, opened }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The pump holds the rest; its end takes the process with it.
        self.shared.ended.cancel();
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// The words and pictures of a message.
struct Payload {
    message: String,
    images: Vec<Value>,
}

impl Payload {
    fn prompt(self) -> Value {
        let mut record = json!({
            "type": "prompt",
            "message": self.message,
            "streamingBehavior": "steer",
        });
        if !self.images.is_empty() {
            record["images"] = Value::Array(self.images);
        }
        record
    }
}

fn read_payload(
    words: &str,
    attachments: &[ChatAttachment],
    dir: &std::path::Path,
) -> std::io::Result<Payload> {
    let message = text_with_attachments(words, attachments, dir);
    let mut images = Vec::new();
    for attachment in attachments {
        let Some(path) = attachment_path(attachment, dir) else {
            continue;
        };
        let value = json!(attachment);
        let Some(mime) = text(&value, "mimeType").filter(|it| it.starts_with("image/")) else {
            continue;
        };
        let bytes = std::fs::read(path)?;
        images.push(json!({
            "type": "image",
            "data": STANDARD.encode(&bytes),
            "mimeType": sniff_image(&bytes).unwrap_or(mime),
        }));
    }
    Ok(Payload { message, images })
}

fn compact_record(instructions: Option<String>) -> Value {
    let mut record = json!({ "type": "compact" });
    if let Some(instructions) = instructions {
        record["customInstructions"] = instructions.into();
    }
    record
}

impl Shared {
    async fn payload(
        &self,
        words: &str,
        attachments: &[ChatAttachment],
    ) -> Result<Payload, AdapterError> {
        let words = words.to_owned();
        let attachments = attachments.to_vec();
        let dir = self.instance.host.attachments_dir.clone();
        let read =
            tokio::task::spawn_blocking(move || read_payload(&words, &attachments, &dir)).await;
        match read {
            Ok(Ok(payload)) => Ok(payload),
            Ok(Err(error)) => Err(self.protocol(format!("Could not read an attachment: {error}"))),
            Err(error) => Err(self.protocol(error.to_string())),
        }
    }

    /// Waits until every prompt sent has been acknowledged.
    async fn drained(&self) {
        loop {
            // Made before the check, so that no wake between is missed.
            let notified = self.drained.notified();
            {
                let state = self.state.lock().await;
                if state.awaiting.is_empty() || state.closed {
                    return;
                }
            }
            notified.await;
        }
    }

    fn may_start(&self, state: &State, input: &StartTurn) -> Result<(), AdapterError> {
        let Some(thread) = state.thread.as_ref() else {
            return Err(self.protocol("Pi session has no registered thread"));
        };
        if thread.turn.is_some() {
            return Err(AdapterError::Protocol {
                driver: self.driver().clone(),
                detail: format!(
                    "Pi provider thread {} already has an active turn",
                    input.provider_thread.id
                ),
                reason: Some("previous_turn_active"),
                payload: None,
                cause: None,
            });
        }
        if state.closed || state.stop_requested {
            return Err(self.protocol("Cannot start a Pi turn after session closure"));
        }
        let wanted = input
            .provider_thread
            .native_thread_ref
            .as_ref()
            .and_then(|it| it.native_id.as_ref())
            .map(|id| id.as_str());
        if !state.is_live_file(wanted) {
            return Err(self.protocol("Pi turn requested for a different native session"));
        }
        if state.wake.is_some() && thread.record.app_thread_id.as_ref() != Some(&input.thread_id) {
            return Err(self.protocol("Pi native wake belongs to a different app thread"));
        }
        Ok(())
    }

    async fn start(self: &Arc<Self>, input: &StartTurn) -> Result<(), AdapterError> {
        if json!(input.runtime_policy.interaction_mode) == "plan" {
            return Err(self.protocol("Pi does not support dedicated Plan mode"));
        }
        if self.rolling_back.load(Ordering::SeqCst) {
            return Err(self.protocol("Cannot start a Pi turn during rollback"));
        }
        if self.lifecycle.try_lock().is_err() {
            return Err(self.protocol("Cannot start a Pi turn during registration"));
        }
        self.drained().await;
        self.may_start(&*self.state.lock().await, input)?;
        let continuation =
            input.message.created_by == "agent" && input.message.creation_source == "provider";
        if !continuation {
            self.apply_selection(&input.model_selection).await?;
        }
        let title = json!(input.app_thread.title);
        let title = title.as_str().unwrap_or_default().to_owned();
        if self.state.lock().await.choices.name.as_deref() != Some(title.as_str()) {
            let command = json!({ "type": "set_session_name", "name": title });
            if self.request(command).await.is_ok() {
                self.state.lock().await.choices.name = Some(title);
            }
        }
        // Read before the turn is installed, so that a failure leaves none.
        let compact = if continuation {
            None
        } else {
            parse_compact(&input.message.text)
        };
        let payload = if continuation || compact.is_some() {
            None
        } else {
            let payload = self.payload(&input.message.text, &input.message.attachments);
            Some(payload.await?)
        };
        let command_only = compact.is_some()
            || payload
                .as_ref()
                .is_some_and(|it| it.message.trim_start().starts_with('/'));

        let mut state = loop {
            let state = self.state.lock().await;
            self.may_start(&state, input)?;
            if state.awaiting.is_empty() {
                break state;
            }
            drop(state);
            self.drained().await;
        };
        let manual = compact.is_some();
        let mut turn = self.new_turn(&mut state, input, command_only, manual)?;
        let wake = self.take_wake(&mut state);
        turn.adopted_wake = wake.is_some() && !continuation;
        let id = turn.id.clone();
        let thread = turn.thread.clone();
        let mut fields = turn.record.clone();
        state.put_turn(turn);
        // A run of the thread holds it open again.
        state.release_wake_holds(None);
        let sent = if let Some(instructions) = compact {
            state
                .compactions_awaiting
                .push((id.clone(), Kind::TurnStart));
            self.connection().send(&compact_record(instructions))
        } else if let Some(payload) = payload {
            let prompt = Prompt {
                id: String::new(),
                turn: id.clone(),
                kind: Kind::TurnStart,
                record: payload.prompt(),
                steer: None,
            };
            self.send_prompt(&mut state, prompt)
        } else {
            Ok(())
        };
        if let Err(error) = sent {
            state.take_turn();
            return Err(self.rpc_failed(error));
        }
        if let Some(reference) = state
            .thread
            .as_ref()
            .and_then(|it| it.record.native_thread_ref.as_ref())
        {
            fields.insert("nativeThreadRef".to_owned(), json!(reference));
        }
        let turn = record::<ProviderTurn>(&state.driver, Value::Object(fields))?;
        state.emit(AdapterEvent::TurnUpdated {
            thread: Some(thread),
            turn: Box::new(turn),
            retained_requests: None,
        });
        let first = state
            .thread
            .as_ref()
            .map(|it| json!(it.record)["firstRunOrdinal"].clone())
            .filter(|it| !it.is_null())
            .unwrap_or_else(|| input.run_ordinal.into());
        state.thread_changed(
            json!({
                "status": "active",
                "firstRunOrdinal": first,
                "lastRunOrdinal": input.run_ordinal,
            }),
            None,
        );
        state.session_status("running", None);
        if let Some(wake) = wake {
            for event in wake.events {
                let kind = text(&event, "type").unwrap_or_default().to_owned();
                // A prompt is under way: what Pi had done before does not end
                // its turn.
                if !continuation && kind == "agent_settled" {
                    if let Some(turn) = state.thread.as_mut().and_then(|it| it.turn.as_mut()) {
                        turn.native_aborted = event["aborted"] == true;
                        turn.settle_when_idle = true;
                    }
                    continue;
                }
                self.dispatch(&mut state, &kind, &event).await;
            }
        } else if continuation {
            // The work was taken or lost, so the run has nothing to show.
            self.finalize(&mut state, true).await;
        }
        if !state.out_of_turn_errors.is_empty() {
            self.connection()
                .inject(json!({ "type": "t3.flush_extension_errors" }));
        }
        Ok(())
    }

    fn new_turn(
        &self,
        state: &mut State,
        input: &StartTurn,
        command_only: bool,
        manual_compaction: bool,
    ) -> Result<Turn, AdapterError> {
        let driver = state.driver.clone();
        let now = state.now();
        let Some(thread) = state.thread.as_mut() else {
            return Err(self.protocol("Pi session has no registered thread"));
        };
        // The turn is named after the thread as it stood: a fork's first turn
        // after the fork's own record, not the row the server made for it.
        let native = format!("{}:attempt:{}", thread.record.id, input.attempt_id);
        let reference = thread.record.native_thread_ref.clone();
        thread.record = input.provider_thread.clone();
        thread.record.native_thread_ref.clone_from(&reference);
        let id = derive::provider_turn(&driver, &native);
        let record = json!({
            "id": id,
            "providerThreadId": input.provider_thread.id,
            "nodeId": input.root_node_id,
            "runAttemptId": input.attempt_id,
            "nativeTurnRef": state.native_ref(&native, "weak"),
            "ordinal": input.provider_turn_ordinal,
            "status": "running",
            "startedAt": now,
            "completedAt": null,
        });
        let Value::Object(mut record) = record else {
            return Err(self.protocol("Failed to build a provider record"));
        };
        if let Some(reference) = &reference {
            record.insert("nativeThreadRef".to_owned(), json!(reference));
        }
        Ok(Turn {
            thread: input.thread_id.clone(),
            run: input.run_id.clone(),
            run_ordinal: input.run_ordinal,
            root_node: input.root_node_id.clone(),
            provider_thread: input.provider_thread.id.clone(),
            id,
            record,
            ordinals: std::collections::HashMap::new(),
            next_ordinal: u64::try_from(input.provider_turn_ordinal).unwrap_or(0) * 100 + 1,
            message: 0,
            streams: indexmap::IndexMap::new(),
            tool_args: std::collections::HashMap::new(),
            tool_started: std::collections::HashMap::new(),
            streamed_tools: indexmap::IndexMap::new(),
            stream_blocks: std::collections::HashMap::new(),
            command_bytes: std::collections::HashMap::new(),
            interrupted: false,
            native_aborted: false,
            saw_activity: false,
            may_be_command_only: command_only,
            compaction_after: None,
            live_used: None,
            message_usage: None::<Map<String, Value>>,
            usage: Usage::default(),
            used_subagents: false,
            over: false,
            settle_generation: 0,
            settle_when_idle: false,
            compaction_cancelled: false,
            manual_compaction,
            compaction: None,
            retrying: None,
            failure: None,
            unread_steers: std::collections::VecDeque::new(),
            stop_refs: None,
            reported_model: None,
            adopted_wake: false,
            rejected: None,
            input: Box::new(input.clone()),
            has_model_prompt: false,
            steers: Vec::new(),
            last_steer: None,
        })
    }

    async fn steer_words(&self, input: &SteerTurn) -> Result<(), AdapterError> {
        let inactive =
            || self.protocol(format!("Pi turn {} is not active", input.provider_turn_id));
        let active = |state: &State| {
            state
                .turn()
                .is_some_and(|turn| turn.id == input.provider_turn_id)
        };
        if !active(&*self.state.lock().await) {
            return Err(inactive());
        }
        let compact = parse_compact(&input.message.text);
        let payload = if compact.is_some() {
            None
        } else {
            let payload = self.payload(&input.message.text, &input.message.attachments);
            Some(payload.await?)
        };
        let mut state = self.state.lock().await;
        if !active(&state) {
            return Err(inactive());
        }
        let sent = if let Some(instructions) = compact {
            if let Some(thread) = state.thread.as_mut()
                && let Some(turn) = thread.turn.as_mut()
            {
                turn.manual_compaction = true;
            }
            state
                .compactions_awaiting
                .push((input.provider_turn_id.clone(), Kind::Steer));
            self.connection().send(&compact_record(instructions))
        } else if let Some(payload) = payload {
            let prompt = Prompt {
                id: String::new(),
                turn: input.provider_turn_id.clone(),
                kind: Kind::Steer,
                record: payload.prompt(),
                steer: Some(input.message.message_id.clone()),
            };
            self.send_prompt(&mut state, prompt)
        } else {
            Ok(())
        };
        sent.map_err(|error| self.rpc_failed(error))?;
        if let Some(turn) = state.thread.as_mut().and_then(|it| it.turn.as_mut()) {
            turn.steers.push(input.message.clone());
            turn.settle_generation += 1;
        }
        Ok(())
    }

    /// Abort leaves queued messages for Pi's next prompt, so Stop takes them
    /// back first.
    async fn clear_queue(&self, id: &ProviderTurnId) {
        let command = json!({ "type": "clear_queue" });
        let Ok(cleared) = self.request_within(command, SHORT).await else {
            return;
        };
        let texts: Vec<&str> = ["steering", "followUp"]
            .iter()
            .filter_map(|key| cleared[*key].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if texts.is_empty() {
            return;
        }
        let plural = if texts.len() == 1 {
            "message"
        } else {
            "messages"
        };
        let mut lines = vec![format!(
            "Stop cleared {} queued {plural} Pi had not read:",
            texts.len()
        )];
        // A message of only pictures comes back empty.
        lines.extend(
            texts
                .iter()
                .filter(|it| !it.is_empty())
                .map(|it| (*it).to_owned()),
        );
        let message = lines.join("\n\n");
        let message = talia_prims::js::slice(&message, 0, Some(2_000));
        let mut state = self.state.lock().await;
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        if turn.id == *id {
            let native = format!("queue-cleared:{id}");
            state.notice(&mut turn, &native, &message, "info", false);
        }
        state.put_turn(turn);
    }

    async fn stop(&self, input: &InterruptTurn) -> Result<(), AdapterError> {
        let id = &input.provider_turn_id;
        let restart = input.request_runtime_restart;
        let (end_process, settling) = {
            let mut state = self.state.lock().await;
            let compacting = state.compacting;
            if state.turn().is_none() && restart {
                self.stop_wake(&mut state).await;
                return Ok(());
            }
            let turn = state
                .thread
                .as_mut()
                .and_then(|it| it.turn.as_mut())
                .filter(|turn| turn.id == *id);
            let Some(turn) = turn else {
                return Err(self.protocol(format!("Pi turn {id} is not active")));
            };
            turn.interrupted = true;
            // Abort misses a manual compaction and what follows a settle.
            let end = restart
                || turn.settle_when_idle
                || turn.compaction.is_some()
                || turn.manual_compaction
                || compacting;
            let settling = turn.settle_when_idle;
            if end {
                state.stop_requested = true;
            }
            (end, settling)
        };
        if !end_process {
            self.clear_queue(id).await;
            if let Err(error) = self.request(json!({ "type": "abort" })).await {
                let mut state = self.state.lock().await;
                if let Some(turn) = state.thread.as_mut().and_then(|it| it.turn.as_mut()) {
                    turn.interrupted = false;
                }
                return Err(self.rpc_failed(error));
            }
            return Ok(());
        }
        if restart && !settling {
            self.clear_queue(id).await;
            let _ = self.request_within(json!({ "type": "abort" }), SHORT).await;
        }
        // Which session and where in it is read while Pi can still say.
        let mut state = self.state.lock().await;
        if state.turn().is_some_and(|turn| turn.id == *id) {
            if let Some(turn) = state.thread.as_mut().and_then(|it| it.turn.as_mut()) {
                turn.settle_generation += 1;
            }
            let get = json!({ "type": "get_state" });
            if let Ok(live) = self.request_within(get, SHORT).await {
                state.adopt_file(&self.cwd, &live);
            }
            if state.turn().is_some_and(|turn| turn.stop_refs.is_none()) {
                let refs = self.tree_refs(&mut state, SHORT).await;
                if let Some(turn) = state.thread.as_mut().and_then(|it| it.turn.as_mut()) {
                    turn.stop_refs = Some(refs);
                }
            }
        }
        // Under the lock, so that what Pi still wrote of the turn is handled
        // once it is gone and nothing more is asked of it.
        self.connection().terminate().await;
        drop(state);
        Ok(())
    }

    /// `get_messages`: only the active branch.
    async fn snapshot(&self, wanted: &ProviderThread) -> Result<ThreadSnapshot, AdapterError> {
        let wanted = wanted
            .native_thread_ref
            .as_ref()
            .and_then(|it| it.native_id.as_ref())
            .map(|id| id.as_str().to_owned());
        let held = {
            let state = self.state.lock().await;
            let bound = state.native_file().map(str::to_owned);
            state
                .thread
                .as_ref()
                .filter(|_| wanted.is_some() && bound == wanted)
                .map(|it| it.record.clone())
        };
        let (Some(own), Some(wanted)) = (held, wanted) else {
            return Err(
                self.protocol("Pi snapshot requested for a thread this session does not host")
            );
        };
        let data = self
            .request(json!({ "type": "get_messages" }))
            .await
            .map_err(|error| self.rpc_failed(error))?;
        let thread = own
            .app_thread_id
            .clone()
            .unwrap_or_else(|| self.thread_id.clone());
        let mut messages = Vec::new();
        for (index, message) in data["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let role = text(message, "role").unwrap_or_default();
            if role != "user" && role != "assistant" {
                continue;
            }
            let said = crate::tool_items::content_text(&message["content"]);
            if said.is_empty() {
                continue;
            }
            #[allow(clippy::cast_possible_truncation)]
            let at = message["timestamp"]
                .as_f64()
                .and_then(|ms| Timestamp::from_epoch_millis(ms as i64))
                .map_or_else(|| json!(own.created_at), |at| json!(at));
            let native = format!("{wanted}:snapshot-message:{index}");
            messages.push(record::<Message>(
                self.driver(),
                json!({
                    "id": derive::message_from_provider_item(self.driver(), &native),
                    "threadId": thread,
                    "runId": null,
                    "nodeId": null,
                    "role": role,
                    "text": said,
                    "attachments": [],
                    "streaming": false,
                    "createdBy": if role == "user" { "user" } else { "agent" },
                    "creationSource": "provider",
                    "createdAt": at,
                    "updatedAt": at,
                }),
            )?);
        }
        Ok(ThreadSnapshot {
            provider_thread: own,
            messages,
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        })
    }

    async fn end(&self) {
        // First, so that a pump that waits for Pi lets go of the state.
        self.ended.cancel();
        {
            let mut state = self.state.lock().await;
            state.closed = true;
            state.generation += 1;
            state.barrier = None;
            state.out = None;
            state.open_tools.clear();
            state.subagents = Default::default();
            self.drop_wake(&mut state);
        }
        self.drained.notify_waiters();
        self.connection().terminate().await;
    }
}

fn cause(error: AdapterError) -> Option<talia_kernel::Cause> {
    Some(Arc::new(error))
}

#[async_trait]
impl SessionRuntime for Session {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.shared.instance.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        &self.shared.instance.driver
    }

    fn provider_session(&self) -> &ProviderSession {
        &self.opened
    }

    fn shown_session(&self) -> ProviderSession {
        self.shared
            .shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            compact: true,
            background_tasks_end_with_process: true,
            can_resume_after_restart: Some(true),
            ..SessionFeatures::default()
        }
    }

    fn idle_timeout_ms(&self) -> Option<u64> {
        Some(IDLE_MS)
    }

    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        let state = self.shared.state.lock().await;
        state.has_background_work(thread.map(|thread| &thread.id))
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let existing = input.existing.as_ref().filter(|_| !input.force_new);
        self.shared
            .register_thread(input.thread_id.clone(), existing, true)
            .await
            .map_err(|error| AdapterError::EnsureThread {
                driver: self.shared.driver().clone(),
                thread: input.thread_id.clone(),
                cause: cause(error),
            })
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let thread = input
            .thread_id
            .clone()
            .or_else(|| input.provider_thread.app_thread_id.clone())
            .unwrap_or_else(|| self.shared.thread_id.clone());
        self.shared
            .register_thread(thread, Some(&input.provider_thread), true)
            .await
            .map_err(|error| AdapterError::ResumeThread {
                driver: self.shared.driver().clone(),
                session: self.shared.session_id.clone(),
                thread: input.provider_thread.id.clone(),
                cause: cause(error),
            })
    }

    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        let result = self.shared.start(&input).await;
        result.map_err(|error| AdapterError::TurnStart {
            driver: self.shared.driver().clone(),
            thread: input.thread_id.clone(),
            provider_thread: input.provider_thread.id.clone(),
            run: input.run_id.clone(),
            refused_before_prompt: false,
            cause: cause(error),
        })
    }

    async fn compact_thread(&self, mut input: StartTurn) -> Result<(), AdapterError> {
        input.message.text = "/compact".to_owned();
        self.start_turn(input).await
    }

    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        let result = self.shared.steer_words(&input).await;
        result.map_err(|error| AdapterError::Steer {
            driver: self.shared.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: input.provider_turn_id.clone(),
            cause: cause(error),
        })
    }

    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        let result = self.shared.stop(&input).await;
        result.map_err(|error| AdapterError::Interrupt {
            driver: self.shared.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: input.provider_turn_id.clone(),
            cause: cause(error),
        })
    }

    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        let mut state = self.shared.state.lock().await;
        self.shared.respond(&mut state, &input)
    }

    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let result = self.shared.snapshot(thread).await;
        result.map_err(|error| AdapterError::ReadThreadSnapshot {
            driver: self.shared.driver().clone(),
            thread: thread.id.clone(),
            cause: cause(error),
        })
    }

    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        let result = self.shared.rollback(&input).await;
        result.map_err(|error| AdapterError::RollbackThread {
            driver: self.shared.driver().clone(),
            thread: input.provider_thread.id.clone(),
            checkpoint: Some(match &input.target {
                RollbackTarget::ThreadStart { checkpoint }
                | RollbackTarget::Turn { checkpoint, .. } => checkpoint.clone(),
            }),
            cause: cause(error),
        })
    }

    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        let result = self.shared.fork(&input).await;
        result.map_err(|error| AdapterError::ForkThread {
            driver: self.shared.driver().clone(),
            thread: input.source.id.clone(),
            cause: cause(error),
        })
    }

    async fn close(&self) {
        self.shared.end().await;
    }
}
