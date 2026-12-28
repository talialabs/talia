//! The session as the orchestrator uses it: turns, steering, Stop and answers.

use std::sync::{Arc, PoisonError};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_claude::prompt::{attachment_path, sniff_image, text_with_attachments};
use talia_contracts::ChatAttachment;
use talia_model::*;
use talia_provider::{
    AdapterError, EnsureThread, ForkThread, InterruptTurn, RequestResponse, ResumeThread,
    RollbackTarget, RollbackThread, SessionFeatures, SessionRuntime, StartTurn, SteerTurn,
    ThreadSnapshot,
};

use super::finish::End;
use super::{Shared, State, Turn};
use crate::msp::REQUEST_TIMEOUT;
use crate::protocol;

const BROWSER: &str = include_str!("../../data/browser.md");
const PICTURES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
/// A turn of Muse's is tried again while Muse is too busy to take it.
const ATTEMPTS: u32 = crate::msp::RETRIES;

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

/// The words and pictures of a message, as Muse takes them.
fn read_parts(
    words: &str,
    attachments: &[ChatAttachment],
    dir: &std::path::Path,
) -> Result<Vec<Value>, String> {
    let mut parts = Vec::new();
    let text = text_with_attachments(words, attachments, dir);
    if !text.is_empty() {
        parts.push(json!({ "type": "text", "text": text }));
    }
    for attachment in attachments {
        let value = json!(attachment);
        let mime = value["mimeType"].as_str().unwrap_or_default();
        if value["type"] != "image" || !PICTURES.contains(&mime) {
            continue;
        }
        let path = attachment_path(attachment, dir)
            .ok_or_else(|| "Muse image attachment is missing".to_owned())?;
        let bytes = std::fs::read(path).map_err(|_| "Cannot read Muse image".to_owned())?;
        parts.push(json!({
            "type": "image",
            "base64Data": STANDARD.encode(&bytes),
            "mediaType": sniff_image(&bytes).unwrap_or(mime),
        }));
    }
    if parts.is_empty() {
        return Err("Muse needs text or an image".to_owned());
    }
    Ok(parts)
}

/// Whether the thread is the one the host has.
fn holds(state: &State, candidate: &ProviderThread) -> bool {
    state.thread.as_ref().is_some_and(|thread| {
        candidate.driver == state.driver
            && candidate.provider_instance_id == state.instance
            && candidate.app_thread_id == thread.app_thread_id
            && candidate
                .native_thread_ref
                .as_ref()
                .and_then(|it| it.native_id.as_ref())
                .map(|id| id.as_str())
                == state.native_session.as_deref()
    })
}

/// The reasoning effort and the model a turn's selection asks for.
struct Wanted {
    effort: Option<String>,
    model: Option<String>,
}

impl Shared {
    async fn parts(
        &self,
        words: &str,
        attachments: &[ChatAttachment],
    ) -> Result<Vec<Value>, AdapterError> {
        let words = words.to_owned();
        let attachments = attachments.to_vec();
        let dir = self.instance.host.attachments_dir.clone();
        let read =
            tokio::task::spawn_blocking(move || read_parts(&words, &attachments, &dir)).await;
        match read {
            Ok(Ok(parts)) => Ok(parts),
            Ok(Err(detail)) => Err(self.protocol(detail)),
            Err(error) => Err(self.protocol(error.to_string())),
        }
    }

    fn wanted(&self, selection: &ModelSelection) -> Result<Wanted, AdapterError> {
        if selection.instance_id != self.instance.id {
            return Err(self.protocol("Model selection belongs to another Muse instance"));
        }
        let catalog = self.instance.models();
        let model = crate::catalog::resolve_model(&catalog, &selection.model);
        let selected = json!(selection)["options"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|option| option["id"] == "reasoningEffort")
            .and_then(|option| option["value"].as_str().map(str::to_owned));
        let capabilities = catalog
            .iter()
            .find(|entry| entry["slug"].as_str() == model.as_deref())
            .map(|entry| entry["capabilities"].clone())
            .filter(|it| !it.is_null())
            .unwrap_or_else(crate::catalog::fallback_capabilities);
        Ok(Wanted {
            effort: crate::catalog::resolve_effort(&capabilities, selected.as_deref()),
            model,
        })
    }

    fn may_start(&self, state: &State, input: &StartTurn) -> Result<(), AdapterError> {
        if !holds(state, &input.provider_thread) || state.broken || state.closed {
            return Err(self.protocol("Muse thread is not attached to this host"));
        }
        if state.active.is_some() {
            return Err(AdapterError::Protocol {
                driver: self.driver().clone(),
                detail: "Muse already has an active turn; queue through the orchestrator"
                    .to_owned(),
                reason: Some("previous_turn_active"),
                payload: None,
                cause: None,
            });
        }
        if json!(input.runtime_policy.interaction_mode) == "plan" {
            return Err(self.protocol("Muse does not support dedicated Plan mode"));
        }
        if json!(input.runtime_policy.runtime_mode).as_str() != Some(&self.runtime_mode) {
            return Err(self.protocol("Runtime policy changes require a fresh Muse host"));
        }
        Ok(())
    }

    /// Stops a turn of an earlier run that is still open here. The runs of a
    /// thread follow each other, so nobody waits for that turn any more: a Stop
    /// can end a run before the server has read that its turn began. Upstream
    /// refuses the new turn then; here the thread goes on. The caller holds
    /// `commands`.
    async fn end_orphan(self: &Arc<Self>, input: &StartTurn) {
        let orphan = {
            let state = self.state.lock().await;
            let earlier = state.running().filter(|turn| {
                turn.thread == input.thread_id && turn.run != input.run_id && !state.broken
            });
            earlier.map(|turn| (turn.native.clone(), turn.id.clone(), turn.compact))
        };
        let Some((native, turn, compact)) = orphan else {
            return;
        };
        tracing::warn!(%turn, "Muse still had the turn of an earlier run; it is stopped");
        // A compaction can only be stopped with its host, which the new turn
        // needs: Muse finishes it and takes the new turn after it.
        if !compact {
            let interrupt = InterruptTurn {
                provider_thread: input.provider_thread.clone(),
                provider_turn_id: turn,
                request_runtime_restart: false,
            };
            if let Err(error) = self.interrupt(&interrupt).await {
                tracing::warn!(%error, "the turn of an earlier run did not stop");
            }
        }
        // Muse may never have got it, or not say that it ended.
        let mut state = self.state.lock().await;
        state.finish_native(&native, &End::new("interrupted", None));
    }

    /// `start`. The caller holds `commands`.
    async fn start(self: &Arc<Self>, input: &StartTurn, compact: bool) -> Result<(), AdapterError> {
        let continuation =
            input.message.created_by == "agent" && input.message.creation_source == "provider";
        if !continuation {
            self.end_orphan(input).await;
        }
        self.may_start(&*self.state.lock().await, input)?;
        let wanted = if continuation {
            Wanted {
                effort: None,
                model: None,
            }
        } else {
            self.wanted(&input.model_selection)?
        };
        let parts = if compact || continuation {
            Vec::new()
        } else {
            self.parts(&input.message.text, &input.message.attachments)
                .await?
        };
        if let Some(model) = &wanted.model
            && self.state.lock().await.model().as_ref() != Some(model)
        {
            let params = json!({ "model": { "modelId": model, "providerId": "meta" } });
            self.command("session/setModel", params, None, 1).await?;
            self.state.lock().await.set_model(model);
        }

        let native = {
            let mut state = self.state.lock().await;
            // The host may have failed meanwhile.
            self.may_start(&state, input)?;
            self.begin(&mut state, input, compact, continuation)
        };
        if continuation {
            return Ok(());
        }
        let started = if compact {
            self.compact(&native).await
        } else {
            self.submit(&native, input, parts, wanted.effort.as_deref())
                .await
        };
        if let Err(error) = &started {
            let detail = match error {
                AdapterError::Protocol { detail, .. } => detail.clone(),
                other => other.to_string(),
            };
            let mut state = self.state.lock().await;
            state.finish_native(&native, &End::new("failed", Some(&detail)));
        }
        started
    }

    /// Makes the turn the running one, under the id it will have in Muse.
    fn begin(
        self: &Arc<Self>,
        state: &mut State,
        input: &StartTurn,
        compact: bool,
        continuation: bool,
    ) -> String {
        let adopted = continuation
            .then(|| state.held_wake().as_ref().map(|wake| wake.native.clone()))
            .flatten();
        let native = adopted.unwrap_or_else(|| self.connection().mint_command_id());
        let driver = self.driver().clone();
        let id = talia_model::derive::provider_turn(
            &driver,
            &format!(
                "{}:{}:{native}",
                self.instance.id,
                state.native_session.as_deref().unwrap_or_default(),
            ),
        );
        let now = state.now();
        let mut native_ref = state.native_ref(&native);
        if compact {
            native_ref["strength"] = "weak".into();
        }
        let mut turn = json!({
            "id": id,
            "providerThreadId": input.provider_thread.id,
            "nodeId": input.root_node_id,
            "runAttemptId": input.attempt_id,
            "nativeTurnRef": native_ref,
            "ordinal": input.provider_turn_ordinal,
            "status": "running",
            "startedAt": now,
            "completedAt": null,
        });
        if let Some(model) = state
            .model()
            .filter(|it| it != crate::catalog::DEFAULT_MODEL)
        {
            turn["model"] = model.into();
        }
        let Value::Object(record) = turn else {
            return native;
        };
        let (done, _) = tokio::sync::watch::channel(false);
        let mut turn = Turn {
            native: native.clone(),
            thread: input.thread_id.clone(),
            run: input.run_id.clone(),
            run_ordinal: input.run_ordinal,
            root_node: input.root_node_id.clone(),
            provider_thread: input.provider_thread.id.clone(),
            app_thread: Box::new(input.app_thread.clone()),
            selection: input.model_selection.clone(),
            record,
            id,
            joined: std::collections::HashSet::new(),
            items: indexmap::IndexMap::new(),
            ordinals: std::collections::HashMap::new(),
            next_ordinal: u64::try_from(input.provider_turn_ordinal).unwrap_or(0) * 100 + 1,
            started: std::collections::HashMap::new(),
            dirty: indexmap::IndexSet::new(),
            settled_requests: std::collections::HashSet::new(),
            retries: Vec::new(),
            done,
            todo_plan: None,
            flush_scheduled: false,
            interrupted: false,
            compact,
        };
        state.thread = Some(input.provider_thread.clone());
        state.active = Some(native.clone());
        state.turn_updated(Some(&input.thread_id), &turn.record);
        let first = json!(input.provider_thread)["firstRunOrdinal"]
            .as_i64()
            .unwrap_or(input.run_ordinal);
        state.thread_changed(json!({
            "status": "active",
            "firstRunOrdinal": first,
            "lastRunOrdinal": input.run_ordinal,
        }));
        state.session_status("running", None);
        // Compaction cannot join a running wake, which stays held for its
        // continuation.
        let held = if compact {
            None
        } else {
            state.held_wake().take()
        };
        if continuation && held.is_none() {
            state.finish(&mut turn, &End::new("completed", None));
            state.put_turn(turn);
            return native;
        }
        if let Some(held) = &held
            && !continuation
        {
            turn.joined.insert(held.native.clone());
        }
        state.put_turn(turn);
        for (method, params) in held.map(|it| it.events).unwrap_or_default() {
            self.handle(state, &method, &params);
        }
        native
    }

    async fn compact(self: &Arc<Self>, native: &str) -> Result<(), AdapterError> {
        let declined = match self
            .command("session/compact", json!({}), Some(native.to_owned()), 1)
            .await
        {
            Ok(value) => match protocol::decode::<protocol::CompactResult>(&value) {
                Ok(result) => match result.status.as_str() {
                    "accepted" => None,
                    "noop" => Some(
                        result
                            .reason
                            .unwrap_or_else(|| "Muse has no context to compact.".to_owned()),
                    ),
                    other => Some(format!(
                        "Muse returned an unsupported compaction status: {other}"
                    )),
                },
                Err(_) => Some("Invalid Muse protocol response".to_owned()),
            },
            // The turn's end reports a compaction that was refused; only a
            // broken host fails the command.
            Err(error) => {
                if self.state.lock().await.broken {
                    return Err(error);
                }
                match error {
                    AdapterError::Protocol { detail, .. } => Some(detail),
                    other => Some(other.to_string()),
                }
            }
        };
        if let Some(detail) = declined {
            let mut state = self.state.lock().await;
            state.finish_native(native, &End::new("failed", Some(&detail)));
        }
        Ok(())
    }

    async fn submit(
        self: &Arc<Self>,
        native: &str,
        input: &StartTurn,
        parts: Vec<Value>,
        effort: Option<&str>,
    ) -> Result<(), AdapterError> {
        let mut roots = vec![super::open::canonical(&self.cwd).await];
        for root in input
            .runtime_policy
            .workspace
            .iter()
            .flat_map(|workspace| &workspace.extra_roots)
        {
            let root = super::open::canonical(root).await;
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        let (model, has_mcp, has_browser) = {
            let state = self.state.lock().await;
            (state.model(), state.has_t3_mcp, state.has_browser)
        };
        let feedback = if has_mcp {
            input.agent_feedback.as_deref().unwrap_or("off")
        } else {
            "off"
        };
        let mut instructions =
            talia_acp::prompt::runtime_instructions(talia_acp::prompt::Harness {
                name: "Muse Code",
                model: model.as_deref().unwrap_or_default(),
                effort,
                feedback,
                linking: true,
                policy: Some(&input.runtime_policy),
            });
        if has_mcp {
            instructions.push('\n');
            instructions.push_str(talia_agent_names::WHOSE_TOOLS);
            instructions.push('\n');
            instructions.push('\n');
            instructions.push_str(talia_agent_names::ASK_ANY);
            instructions.push('\n');
        }
        if has_browser {
            instructions.push('\n');
            instructions.push_str(&talia_agent_names::text(talia_prims::js::trim(BROWSER)));
            instructions.push('\n');
        }
        let mut input_parts = vec![json!({ "type": "text", "text": instructions })];
        input_parts.extend(parts);
        let shown = if input.message.text.is_empty() {
            "Image attachment"
        } else {
            &input.message.text
        };
        let mut params = json!({
            "input": input_parts,
            "displayText": shown,
            "workspaceRoots": roots,
            "ifBusy": "queue",
        });
        if let Some(effort) = effort {
            params["reasoningEffort"] = effort.into();
        }
        let value = self
            .command("turn/start", params, Some(native.to_owned()), ATTEMPTS)
            .await?;
        let result: protocol::TurnResult = protocol::decode(&value)
            .map_err(|_| self.protocol("Invalid Muse protocol response"))?;
        if result.turn_id != native {
            let mut state = self.state.lock().await;
            self.fail_host(&mut state, "Muse admitted an unowned turn");
            return Err(self.protocol("Muse admitted the turn under an unexpected identity"));
        }
        Ok(())
    }

    /// The running turn, when it is the one named.
    fn running_as(state: &State, thread: &ProviderThread, turn: &ProviderTurnId) -> Option<String> {
        state
            .running()
            .filter(|running| running.id == *turn && holds(state, thread))
            .map(|running| running.native.clone())
    }

    async fn steer(self: &Arc<Self>, input: &SteerTurn) -> Result<(), AdapterError> {
        let native = {
            let state = self.state.lock().await;
            let native = Self::running_as(&state, &input.provider_thread, &input.provider_turn_id);
            if state.running().is_some_and(|turn| turn.compact) {
                None
            } else {
                native
            }
        };
        let Some(native) = native else {
            return Err(self.protocol("This Muse turn cannot be steered"));
        };
        let parts = self
            .parts(&input.message.text, &input.message.attachments)
            .await?;
        let params = json!({ "expectedTurnId": native, "input": parts });
        let value = self.command("turn/steer", params, None, 1).await?;
        let result: protocol::TurnResult = protocol::decode(&value)
            .map_err(|_| self.protocol("Invalid Muse protocol response"))?;
        if result.turn_id != native {
            return Err(self.protocol("Muse steering targeted a different turn"));
        }
        Ok(())
    }

    /// Compaction has no Stop, so its host goes.
    async fn stop_compaction(self: &Arc<Self>, native: &str) -> Result<(), AdapterError> {
        let connection = {
            let mut state = self.state.lock().await;
            if state.active.as_deref() != Some(native) {
                return Ok(());
            }
            state.epoch += 1;
            self.connection()
        };
        connection.close().await;
        let mut state = self.state.lock().await;
        state.broken = true;
        *state.held_wake() = None;
        state.finish_native(
            native,
            &End {
                broken: true,
                ..End::new("interrupted", None)
            },
        );
        state.settle_observed("interrupted");
        state.session_status("stopped", None);
        state.out = None;
        Ok(())
    }

    async fn interrupt(self: &Arc<Self>, input: &InterruptTurn) -> Result<(), AdapterError> {
        let (native, joined, compact, mut done) = {
            let mut state = self.state.lock().await;
            // Ending a turn that has ended is done, unless Muse still runs
            // work Stop cannot end.
            if state.active.is_none()
                && input.request_runtime_restart
                && state.observed.is_empty()
                && state.held_wake().is_none()
            {
                return Ok(());
            }
            let native = Self::running_as(&state, &input.provider_thread, &input.provider_turn_id);
            let Some(mut turn) = native.and_then(|native| state.take_turn(&native)) else {
                return Err(self.protocol("This Muse turn is no longer active"));
            };
            turn.interrupted = true;
            let found = (
                turn.native.clone(),
                turn.joined.iter().cloned().collect::<Vec<_>>(),
                turn.compact,
                turn.done.subscribe(),
            );
            state.put_turn(turn);
            found
        };
        if compact {
            return self.stop_compaction(&native).await;
        }
        // Muse runs a joined turn first, so Stop must end it too.
        for turn in joined {
            let params = json!({ "turnId": turn });
            let _ = self.command("turn/interrupt", params, None, 1).await;
        }
        let params = json!({ "turnId": native });
        self.command("turn/interrupt", params, None, 1).await?;
        let ended = done.wait_for(|ended| *ended);
        let clock = &*self.instance.host.env.clock;
        if talia_prims::timeout(clock, REQUEST_TIMEOUT, ended)
            .await
            .is_none()
        {
            let mut state = self.state.lock().await;
            self.fail_host(&mut state, "Muse did not confirm interruption");
            return Err(self.protocol("Muse did not confirm interruption"));
        }
        Ok(())
    }

    async fn snapshot(
        self: &Arc<Self>,
        current: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        if !holds(&*self.state.lock().await, current) {
            return Err(self.protocol("Snapshot requested for a different Muse thread"));
        }
        let value = self
            .read("session/read", json!({ "excludeItems": false }))
            .await?;
        let result: protocol::SessionResult = protocol::decode(&value)
            .map_err(|_| self.protocol("Invalid Muse protocol response"))?;
        let state = self.state.lock().await;
        if state.native_session.as_deref() != Some(&result.session.session_id) {
            return Err(self.protocol("Muse snapshot belongs to a different session"));
        }
        let items = result
            .history
            .and_then(|history| {
                history
                    .items
                    .or_else(|| history.snapshot.map(|it| it.state.items))
            })
            .unwrap_or_default();
        let now = state.now();
        let thread = current.app_thread_id.as_ref().unwrap_or(&self.thread_id);
        let messages = items
            .iter()
            .filter(|item| matches!(item.kind.as_str(), "agentMessage" | "userMessage"))
            .filter_map(|item| {
                let answer = item.kind == "agentMessage";
                let id = talia_model::derive::message_from_provider_item(
                    self.driver(),
                    &format!(
                        "{}:{}:{}:{}",
                        self.instance.id,
                        current.id,
                        item.turn_id.as_deref().unwrap_or("history"),
                        item.item_id,
                    ),
                );
                state.read::<Message>(json!({
                    "id": id,
                    "threadId": thread,
                    "runId": null,
                    "nodeId": null,
                    "role": if answer { "assistant" } else { "user" },
                    "text": item.text.as_deref().unwrap_or_default(),
                    "attachments": [],
                    "streaming": item.status == "inProgress",
                    "createdBy": if answer { "agent" } else { "user" },
                    "creationSource": "provider",
                    "createdAt": now,
                    "updatedAt": now,
                }))
            })
            .map(|message| *message)
            .collect();
        let runtime_requests = state
            .pending
            .values()
            .filter(|pending| pending.shown)
            .filter_map(|pending| state.read::<RuntimeRequest>(pending.request.clone()))
            .map(|request| *request)
            .collect();
        Ok(ThreadSnapshot {
            provider_thread: current.clone(),
            messages,
            reasoning_messages: Vec::new(),
            runtime_requests,
            provider_payload: Some(json!(items)),
        })
    }

    async fn close(&self) {
        {
            let mut state = self.state.lock().await;
            if !state.closed {
                state.closed = true;
                state.epoch += 1;
                if let Some(active) = state.active.clone() {
                    state.finish_native(
                        &active,
                        &End {
                            broken: true,
                            ..End::new("cancelled", Some("Muse session closed"))
                        },
                    );
                }
                state.settle_observed("cancelled");
                state.out = None;
            }
        }
        self.ended.cancel();
        self.connection().close().await;
    }
}

#[async_trait]
impl SessionRuntime for Session {
    fn instance_id(&self) -> &ProviderInstanceId {
        &self.shared.instance.id
    }

    fn driver(&self) -> &ProviderDriverKind {
        self.shared.driver()
    }

    fn provider_session(&self) -> &ProviderSession {
        &self.opened
    }

    /// Upstream's `providerSession` stays as it was opened; only what its
    /// start is doing is added.
    fn shown_session(&self) -> ProviderSession {
        let mut session = self.opened.clone();
        session.startup_phase = self
            .shared
            .shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .startup_phase
            .clone();
        session
    }

    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            compact: true,
            background_tasks_end_with_process: true,
            ..SessionFeatures::default()
        }
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let _one = self.shared.commands.lock().await;
        let runtime_mode = json!(input.runtime_policy.runtime_mode);
        let registered = self
            .shared
            .register(
                &input.thread_id,
                &input.model_selection,
                runtime_mode.as_str().unwrap_or_default(),
                input.existing.as_ref(),
            )
            .await;
        registered.map_err(|error| AdapterError::EnsureThread {
            driver: self.shared.driver().clone(),
            thread: input.thread_id.clone(),
            cause: Some(talia_kernel::cause(error)),
        })
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let _one = self.shared.commands.lock().await;
        let thread = input
            .thread_id
            .as_ref()
            .or(input.provider_thread.app_thread_id.as_ref())
            .unwrap_or(&self.shared.thread_id);
        let runtime_mode = input
            .runtime_policy
            .as_ref()
            .and_then(|it| json!(it.runtime_mode).as_str().map(str::to_owned))
            .unwrap_or_else(|| self.shared.runtime_mode.clone());
        let registered = self
            .shared
            .register(
                thread,
                input.model_selection.as_ref().unwrap_or(&self.shared.model),
                &runtime_mode,
                Some(&input.provider_thread),
            )
            .await;
        registered.map_err(|error| AdapterError::ResumeThread {
            driver: self.shared.driver().clone(),
            session: self.shared.session_id.clone(),
            thread: input.provider_thread.id.clone(),
            cause: Some(talia_kernel::cause(error)),
        })
    }

    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        let _one = self.shared.commands.lock().await;
        let started = self.shared.start(&input, false).await;
        started.map_err(|error| AdapterError::TurnStart {
            driver: self.shared.driver().clone(),
            thread: input.thread_id.clone(),
            provider_thread: input.provider_thread.id.clone(),
            run: input.run_id.clone(),
            refused_before_prompt: false,
            cause: Some(talia_kernel::cause(error)),
        })
    }

    async fn compact_thread(&self, input: StartTurn) -> Result<(), AdapterError> {
        let _one = self.shared.commands.lock().await;
        self.shared.start(&input, true).await
    }

    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        let _one = self.shared.commands.lock().await;
        let steered = self.shared.steer(&input).await;
        steered.map_err(|error| AdapterError::Steer {
            driver: self.shared.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: input.provider_turn_id.clone(),
            cause: Some(talia_kernel::cause(error)),
        })
    }

    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        let _one = self.shared.commands.lock().await;
        let interrupted = self.shared.interrupt(&input).await;
        interrupted.map_err(|error| AdapterError::Interrupt {
            driver: self.shared.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: input.provider_turn_id.clone(),
            cause: Some(talia_kernel::cause(error)),
        })
    }

    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        let answered = self.shared.respond(&input).await;
        answered.map_err(|error| AdapterError::RespondToRequest {
            driver: self.shared.driver().clone(),
            request: input.request_id.clone(),
            cause: Some(talia_kernel::cause(error)),
        })
    }

    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let _one = self.shared.commands.lock().await;
        let read = self.shared.snapshot(thread).await;
        read.map_err(|error| AdapterError::ReadThreadSnapshot {
            driver: self.shared.driver().clone(),
            thread: thread.id.clone(),
            cause: Some(talia_kernel::cause(error)),
        })
    }

    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        let checkpoint = match &input.target {
            RollbackTarget::ThreadStart { checkpoint }
            | RollbackTarget::Turn { checkpoint, .. } => checkpoint.clone(),
        };
        Err(AdapterError::RollbackThread {
            driver: self.shared.driver().clone(),
            thread: input.provider_thread.id.clone(),
            checkpoint: Some(checkpoint),
            cause: Some(talia_kernel::cause(self.shared.protocol(
                "Muse Code does not support conversation rollback in T3 Code.",
            ))),
        })
    }

    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        Err(AdapterError::ForkThread {
            driver: self.shared.driver().clone(),
            thread: input.source.id.clone(),
            cause: Some(talia_kernel::cause(
                self.shared
                    .protocol("Muse Code does not support native forks in T3 Code."),
            )),
        })
    }

    async fn has_background_work(&self, _thread: Option<&ProviderThread>) -> bool {
        let state = self.shared.state.lock().await;
        !state.observed.is_empty() || state.held_wake().is_some()
    }

    async fn close(&self) {
        self.shared.close().await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_session_is_told_no_old_name() {
        let told = talia_agent_names::text(super::BROWSER);
        assert_eq!(talia_agent_names::old_name(&told), None, "{told}");
    }
}
