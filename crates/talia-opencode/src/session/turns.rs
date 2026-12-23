//! What a caller does with a session: turns, their prompts, Stop and answers.

use std::collections::HashSet;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::prompt::{Harness, runtime_instructions};
use talia_claude::prompt::{text_with_attachments, trim_message_text};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::*;
use talia_provider::{
    AdapterError, EnsureThread, ForkThread, InterruptTurn, PreparedCompaction, RequestResponse,
    ResumeThread, RollbackTarget, RollbackThread, SessionFeatures, SessionRuntime, StartTurn,
    SteerTurn, ThreadSnapshot, TurnMessage,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::records::{self, Ending};
use super::requests::{Asked, question_answers};
use super::threads::ThreadError;
use super::{Action, Admission, Shared, Signal, State, Turn, option_of, parse_model};
use crate::client::ClientError;
use crate::permissions;

/// How long Stop, an answer and the admission of a command may take.
pub(super) const CONFIRM: Duration = Duration::from_secs(10);

/// What went wrong while a prompt was being sent.
#[derive(Debug, thiserror::Error)]
enum SendError {
    #[error(transparent)]
    Server(#[from] ClientError),
    #[error("OpenCode command admission did not complete within 10 seconds.")]
    CommandTimeout,
}

pub(crate) struct Session {
    shared: Arc<Shared>,
}

impl Session {
    pub(super) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The reader lets go, and with it the server is ended.
        self.shared.ended.cancel();
    }
}

fn cause(
    error: impl std::error::Error + Send + Sync + 'static,
) -> Option<std::sync::Arc<dyn std::error::Error + Send + Sync>> {
    Some(Arc::new(error))
}

/// Aborts the sessions of subagents below `root` (`abortDescendants`).
pub(super) async fn abort_descendants(shared: &Shared, root: &str) -> Result<(), ClientError> {
    let mut visited = HashSet::from([root.to_owned()]);
    let mut waiting = vec![root.to_owned()];
    let mut failure = None;
    while let Some(session) = waiting.pop() {
        if session != root {
            let path = format!("/session/{session}/abort");
            if let Err(error) = shared.client.post(&path, None).await
                && error.status != Some(404)
            {
                failure.get_or_insert(error);
            }
        }
        match shared
            .client
            .get(&format!("/session/{session}/children"))
            .await
        {
            Ok(children) => {
                for child in children.as_array().into_iter().flatten() {
                    if let Some(id) = child["id"].as_str()
                        && visited.insert(id.to_owned())
                    {
                        waiting.push(id.to_owned());
                    }
                }
            }
            Err(error) if error.status == Some(404) => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

/// Ends the session: its server too, when talia started it.
pub(super) async fn close(shared: &Shared) {
    let roots: Vec<String> = {
        let mut state = shared.lock();
        state.closing = true;
        state.drop_wakes();
        // Aborting a thread's session ends its subagents' too.
        let threads = state.threads.iter();
        let threads = threads.filter(|(_, thread)| thread.child.is_none());
        threads.map(|(native, _)| native.clone()).collect()
    };
    // While the server still answers: the copies are its sessions.
    shared.close_copies().await;
    let clock = &*shared.instance.host.env.clock;
    // A server that stays has to stop working for this session.
    if shared.external {
        for root in roots {
            let path = format!("/session/{root}/abort");
            let abort = shared.client.post(&path, None);
            let second = Duration::from_secs(1);
            if let Some(Err(error)) = talia_prims::timeout(clock, second, abort).await {
                tracing::warn!(%error, "could not stop an OpenCode session");
            }
            let below = abort_descendants(shared, &root);
            if let Some(Err(error)) = talia_prims::timeout(clock, second, below).await {
                tracing::warn!(%error, "could not stop OpenCode's subagents");
            }
        }
    }
    shared.ended.cancel();
    let server = {
        let mut held = shared.server.lock().unwrap_or_else(PoisonError::into_inner);
        held.take()
    };
    if let Some(server) = server {
        server.close().await;
    }
    shared.lock().close_events();
}

impl Shared {
    fn ended_stream(&self) -> AdapterError {
        self.protocol(
            "OpenCode event stream has ended; reconnect the provider session before starting another turn.",
        )
    }

    fn not_active(&self, turn: &ProviderTurnId) -> AdapterError {
        self.protocol(format!("OpenCode turn {turn} is not active"))
    }

    /// The text and files of a message (`resolvePromptParts`).
    async fn parts(&self, message: &TurnMessage) -> Vec<Value> {
        let dir = self.instance.host.attachments_dir.clone();
        let text = message.text.clone();
        let attachments = message.attachments.clone();
        let read = tokio::task::spawn_blocking(move || {
            let text = text_with_attachments(&text, &attachments, &dir);
            let text = trim_message_text(&text).to_owned();
            (text, crate::prompt::file_parts(&attachments, &dir))
        });
        let (text, files) = read.await.unwrap_or_default();
        let text = (!text.is_empty()).then(|| json!({"type": "text", "text": text}));
        text.into_iter().chain(files).collect()
    }

    /// Submits a prompt of the running turn (`submitPrompt`). `parts` of a
    /// message that names a command become its call.
    async fn submit(
        self: &Arc<Self>,
        native: &str,
        message_id: &str,
        parts: Vec<Value>,
        text: &str,
        cancel: &CancellationToken,
    ) -> Result<(), SendError> {
        let Some((model, agent, variant, feedback, policy)) = ({
            let state = self.lock();
            let turn = state.threads.get(native).and_then(|it| it.turn.as_ref());
            turn.map(|turn| {
                let plan = turn.policy.interaction_mode == ProviderInteractionMode::Plan;
                let agent =
                    option_of(&turn.selection, "agent").or_else(|| plan.then(|| "plan".to_owned()));
                let variant = option_of(&turn.selection, "variant")
                    .filter(|it| it != crate::catalog::DEFAULT_VARIANT);
                (
                    turn.selection.model.to_string(),
                    agent,
                    variant,
                    turn.feedback.clone(),
                    turn.policy.clone(),
                )
            })
        }) else {
            return Ok(());
        };
        // Only a catalog that does not list it drops a variant.
        let variant = match variant {
            Some(variant) => {
                let entry = self.catalog_model(&model).await;
                let listed = entry.is_none_or(|it| it.variants.contains(&variant));
                listed.then_some(variant)
            }
            None => None,
        };
        let runtime = runtime_instructions(Harness {
            name: "OpenCode",
            model: &model,
            effort: variant.as_deref(),
            feedback: if self.own_tools { &feedback } else { "off" },
            linking: true,
            policy: Some(&policy),
        });
        let system = self
            .orchestration
            .iter()
            .map(String::as_str)
            .chain([runtime.as_str()])
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let command = self.command(text, cancel).await;
        // Nothing is sent for a turn that is over or was stopped.
        let live = {
            let mut state = self.lock();
            let turn = state
                .threads
                .get_mut(native)
                .and_then(|it| it.turn.as_mut());
            match turn {
                Some(turn) if !turn.interrupted && !cancel.is_cancelled() => {
                    if turn.unsent_prompt.as_deref() == Some(message_id) {
                        turn.unsent_prompt = None;
                    }
                    true
                }
                _ => false,
            }
        };
        if !live {
            return Ok(());
        }
        let Some((provider, name)) = parse_model(&model) else {
            return Ok(());
        };
        if let Some((command, arguments)) = command {
            let mut body = json!({
                "messageID": message_id,
                "command": command,
                "arguments": arguments,
                "model": format!("{provider}/{name}"),
            });
            if let Some(agent) = &agent {
                body["agent"] = json!(agent);
            }
            if let Some(variant) = &variant {
                body["variant"] = json!(variant);
            }
            let files = parts.into_iter().filter(|part| part["type"] == "file");
            body["parts"] = Value::Array(files.collect());
            return self.run_command(native, message_id, body, cancel).await;
        }
        let mut body = json!({
            "messageID": message_id,
            "model": {"providerID": provider, "modelID": name},
        });
        if let Some(agent) = &agent {
            body["agent"] = json!(agent);
        }
        body["system"] = json!(system);
        if let Some(variant) = &variant {
            body["variant"] = json!(variant);
        }
        body["parts"] = Value::Array(parts);
        let path = format!("/session/{native}/prompt_async");
        tokio::select! {
            () = cancel.cancelled() => Ok(()),
            sent = self.client.post(&path, Some(&body)) => sent.map(|_| ()).map_err(Into::into),
        }
    }

    /// The command a message names, with its arguments.
    async fn command(&self, text: &str, cancel: &CancellationToken) -> Option<(String, String)> {
        let text = talia_prims::js::trim(text).strip_prefix('/')?;
        let end = text
            .find(talia_prims::js::is_js_whitespace)
            .unwrap_or(text.len());
        let (name, rest) = text.split_at(end);
        if name.is_empty() {
            return None;
        }
        let listed = self.client.get("/command");
        let limit = talia_prims::timeout(&*self.instance.host.env.clock, CONFIRM, listed);
        let listed = tokio::select! {
            () = cancel.cancelled() => return None,
            listed = limit => listed?.ok()?,
        };
        let listed = listed.as_array()?;
        listed.iter().find(|it| it["name"] == name)?;
        let arguments = talia_prims::js::trim_start(rest);
        Some((name.to_owned(), arguments.to_owned()))
    }

    /// A command answers when its reply is written, so its message showing up
    /// is what says it was taken.
    async fn run_command(
        self: &Arc<Self>,
        native: &str,
        message_id: &str,
        body: Value,
        cancel: &CancellationToken,
    ) -> Result<(), SendError> {
        let (taken, mut receipt) = watch::channel(false);
        self.lock().receipts.insert(message_id.to_owned(), taken);
        let (done, mut answered) = watch::channel(None::<Result<(), ClientError>>);
        let sender = self.turn_of(native);
        let shared = Arc::clone(self);
        let path = format!("/session/{native}/command");
        let (of, id) = (native.to_owned(), message_id.to_owned());
        let stop = cancel.clone();
        tokio::spawn(async move {
            let result = tokio::select! {
                () = stop.cancelled() => return,
                () = shared.ended.cancelled() => return,
                result = shared.client.post(&path, Some(&body)) => result.map(|_| ()),
            };
            let seen = {
                let mut state = shared.lock();
                let seen = state.receipts.remove(&id);
                seen.is_none_or(|it| *it.borrow())
            };
            // Once it was taken, the events own how the turn ends.
            if let Err(error) = &result
                && !seen
                && shared.turn_of(&of) == sender
            {
                let message = error.message.clone();
                shared.fail_turn(&of, &message);
            }
            done.send_replace(Some(result));
        });
        let waited = async {
            tokio::select! {
                _ = receipt.wait_for(|taken| *taken) => Ok(()),
                result = answered.wait_for(Option::is_some) => match result {
                    Ok(result) => result.clone().unwrap_or(Ok(())).map_err(SendError::from),
                    Err(_) => Ok(()),
                },
            }
        };
        let limit = talia_prims::timeout(&*self.instance.host.env.clock, CONFIRM, waited);
        match limit.await {
            Some(result) => result,
            None => {
                cancel.cancel();
                self.lock().receipts.remove(message_id);
                self.fail_turn(native, &SendError::CommandTimeout.to_string());
                Err(SendError::CommandTimeout)
            }
        }
    }

    /// The turn a thread's session runs, and which of its prompts.
    fn turn_of(&self, native: &str) -> Option<(ProviderTurnId, u64)> {
        let state = self.lock();
        let turn = state.threads.get(native)?.turn.as_ref()?;
        Some((turn.id.clone(), turn.admission.generation))
    }

    /// Ends the running turn of a thread as failed to be submitted.
    fn fail_turn(&self, native: &str, message: &str) {
        let failure =
            talia_provider::failure::provider_failure(talia_provider::failure::FailureInput {
                class: Some(FailureClass::ProviderError),
                // The message of an SDK error is not shown, as upstream's is not.
                message: None,
                ..Default::default()
            });
        tracing::warn!(%message, "OpenCode did not take a prompt");
        self.update(|state, out| {
            state.finalize(native, out, Ending::failed(failure), None);
        });
    }

    /// Stops a turn of an earlier run that is still open here: a Stop can end a
    /// run before the server has read that its turn began, and the runs of a
    /// thread follow each other, so nobody waits for that turn. Upstream refuses
    /// the new turn then; here the thread goes on.
    async fn end_orphan(&self, native: &str, input: &StartTurn) {
        let of_another_run = |state: &State| {
            let turn = state.threads.get(native)?.turn.as_ref()?;
            let attempt = turn.record.get("runAttemptId").and_then(Value::as_str);
            (turn.is_root
                && turn.thread == input.thread_id
                && attempt != Some(input.attempt_id.as_str()))
            .then(|| turn.id.clone())
        };
        let Some(id) = of_another_run(&self.lock()) else {
            return;
        };
        tracing::warn!(turn = %id, "OpenCode still had the turn of an earlier run; it is stopped");
        let stop = InterruptTurn {
            provider_thread: input.provider_thread.clone(),
            provider_turn_id: id.clone(),
            request_runtime_restart: false,
        };
        if let Err(error) = self.interrupt_of(&stop).await {
            tracing::warn!(%error, "could not stop it");
        }
        // The abort's idle may still be to come.
        self.update(|state, out| {
            if of_another_run(state).as_ref() == Some(&id) {
                state.finalize(native, out, Ending::of("interrupted"), None);
            }
        });
    }

    async fn start_turn_of(self: &Arc<Self>, input: &StartTurn) -> Result<(), StartError> {
        {
            let state = self.lock();
            if state.closing || state.lost.is_some() {
                return Err(self.ended_stream().into());
            }
        }
        let native = self.native_id(&input.provider_thread)?;
        self.end_orphan(&native, input).await;
        let busy = || AdapterError::Protocol {
            driver: self.driver().clone(),
            detail: format!(
                "OpenCode provider thread {} already has an active turn",
                input.provider_thread.id
            ),
            reason: Some("previous_turn_active"),
            payload: None,
            cause: None,
        };
        match self.lock().threads.get(&native) {
            None => {
                return Err(self
                    .protocol(format!("OpenCode session {native} is not registered"))
                    .into());
            }
            Some(thread) if thread.turn.is_some() => return Err(busy().into()),
            Some(_) => {}
        }
        let continuation =
            input.message.created_by == "agent" && input.message.creation_source == "provider";
        let model = input.model_selection.model.to_string();
        let Some((provider, name)) = parse_model(&model) else {
            return Err(self
                .protocol(format!(
                    "OpenCode model '{model}' must use provider/model format"
                ))
                .into());
        };
        self.apply_permissions(&native, &input.runtime_policy)
            .await?;
        if self.compacts_beside() {
            // Read here, so that the scheduler's `compaction_threshold` needs
            // no request.
            tokio::join!(self.catalog_model(&model), self.read_compaction_config());
        }
        let compaction = !continuation
            && talia_prims::js::trim(&input.message.text) == "/compact"
            && input.message.attachments.is_empty();
        let parts = if compaction || continuation || input.resume {
            Vec::new()
        } else {
            let parts = self.parts(&input.message).await;
            if parts.is_empty() {
                return Err(self
                    .protocol("OpenCode turns require text or at least one valid attachment")
                    .into());
            }
            parts
        };
        let env = &self.instance.host.env;
        let synthetic = format!("{native}:attempt:{}", input.attempt_id);
        let id = derive::provider_turn(self.driver(), &synthetic);
        let started = env.now();
        let record = json!({
            "id": id,
            "providerThreadId": input.provider_thread.id,
            "nodeId": input.root_node_id,
            "runAttemptId": input.attempt_id,
            "nativeTurnRef": {"driver": self.driver(), "nativeId": synthetic, "strength": "weak"},
            "ordinal": input.provider_turn_ordinal,
            "status": "running",
            "startedAt": started,
            "completedAt": null,
        });
        let Value::Object(record) = record else {
            return Ok(());
        };
        let mut random = [0_u8; 28];
        getrandom::fill(&mut random).map_err(|error| self.protocol(error.to_string()))?;
        let cancel = CancellationToken::new();
        let (settled, _) = watch::channel(false);
        let lifecycle = self.lifecycle.lock().await;
        if !continuation {
            self.undecided_wake(&native).await;
        }
        let order = self.order.lock().await;
        let (message_id, wake) = self.update(|state, out| {
            if state.closing || state.lost.is_some() {
                return Err(self.ended_stream());
            }
            let now = out.now.epoch_millis();
            let message_id = (!continuation).then(|| state.message_id(now, random));
            let Some(thread) = state.threads.get_mut(&native) else {
                return Err(self.ended_stream());
            };
            if thread.turn.is_some() {
                return Err(busy());
            }
            thread.compaction_model = Some(model.clone());
            let generation = thread.next_generation;
            thread.next_generation += 1;
            // What OpenCode did by itself since the last turn is this one's now.
            let wake = thread.wake.take();
            let first = serde_json::to_value(thread.record.first_run_ordinal).unwrap_or_default();
            let mut turn = Turn {
                thread: input.thread_id.clone(),
                run: Some(input.run_id.clone()),
                is_root: true,
                app_thread: input.app_thread.clone(),
                root_node: input.root_node_id.clone(),
                provider_thread: thread.record.id.clone(),
                asked_thread: input.provider_thread.id.clone(),
                id: id.clone(),
                record,
                run_ordinal: input.run_ordinal,
                started_at: started,
                ordinals: Default::default(),
                next_ordinal: u64::try_from(input.provider_turn_ordinal).unwrap_or(0) * 100 + 1,
                usage: Default::default(),
                parts: Default::default(),
                message_parts: Default::default(),
                tool_names: Default::default(),
                mcp_servers: None,
                running_node: None,
                held_text: None,
                native_user_message: None,
                unsent_prompt: message_id.clone().filter(|_| !compaction),
                admission_message: message_id.clone(),
                admission: Admission {
                    generation,
                    pending: !compaction && !continuation,
                    accepted: compaction || continuation,
                    ..Admission::default()
                },
                interrupted: false,
                context_overflow: None,
                plan: None,
                retry: None,
                cancel: cancel.clone(),
                settled: settled.clone(),
                submitting: !continuation,
                uncertain: false,
                selection: input.model_selection.clone(),
                policy: input.runtime_policy.clone(),
                feedback: input
                    .agent_feedback
                    .clone()
                    .unwrap_or_else(|| "off".to_owned()),
                prior_wake: None,
                prior_wake_prompts: Default::default(),
            };
            if !continuation && let Some(wake) = &wake {
                turn.prior_wake = Some(wake.settled.clone());
                let prompts = wake.events.iter().filter_map(|event| {
                    let info = &event["properties"]["info"];
                    let asked = event["type"] == "message.updated" && info["role"] == "user";
                    info["id"].as_str().filter(|_| asked).map(str::to_owned)
                });
                turn.prior_wake_prompts = prompts.collect();
            }
            if let Some(message_id) = &message_id {
                turn.usage.prompts.insert(message_id.clone());
            }
            records::provider_turn(&turn, out, "running", None, false, None);
            thread.turn = Some(turn);
            let first = if first.is_null() {
                json!(input.run_ordinal)
            } else {
                first
            };
            state.thread_changed(
                &native,
                out,
                json!({
                    "status": "active",
                    "firstRunOrdinal": first,
                    "lastRunOrdinal": input.run_ordinal,
                }),
            );
            state.session_status("running", Some(Value::Null), out);
            // Stop or a newer turn took the wake first: nothing is left to run.
            if continuation && wake.is_none() {
                state.finalize(&native, out, Ending::of("completed"), None);
            }
            Ok((message_id, wake))
        })?;
        if let Some(wake) = wake {
            self.replay(&native, &id, wake.events, !continuation).await;
        }
        drop(order);
        drop(lifecycle);
        // A wake that runs already needs no prompt.
        let Some(message_id) = message_id else {
            return Ok(());
        };
        if !self.prior_wake_over(&native).await {
            settled.send_replace(true);
            return Ok(());
        }
        if compaction {
            let body = json!({"providerID": provider, "modelID": name, "auto": false});
            let path = format!("/session/{native}/summarize");
            let result = tokio::select! {
                () = cancel.cancelled() => Ok(Value::Null),
                result = self.client.post(&path, Some(&body)) => result,
            };
            let window = self.window(&native).await;
            self.update(|state, out| {
                let lost = state.lost.is_some();
                let Some(turn) = state
                    .threads
                    .get_mut(&native)
                    .and_then(|it| it.turn.as_mut())
                else {
                    return;
                };
                let interrupted = turn.interrupted;
                match &result {
                    Ok(_) => {
                        if !interrupted && turn.context_overflow.is_none() && !lost {
                            records::compaction(turn, out);
                        }
                        let status = if interrupted {
                            "interrupted"
                        } else {
                            "completed"
                        };
                        state.finalize(&native, out, Ending::of(status), window);
                    }
                    Err(_) if interrupted => {
                        state.finalize(&native, out, Ending::of("interrupted"), window);
                    }
                    Err(_) => {
                        let failure = talia_provider::failure::provider_failure(
                            talia_provider::failure::FailureInput {
                                class: Some(FailureClass::ProviderError),
                                ..Default::default()
                            },
                        );
                        state.finalize(&native, out, Ending::failed(failure), window);
                    }
                }
            });
            settled.send_replace(true);
            return result.map(|_| ()).map_err(StartError::Server);
        }
        let sent = self
            .submit(&native, &message_id, parts, &input.message.text, &cancel)
            .await;
        let failed = sent.is_err() && !cancel.is_cancelled();
        if failed && let Err(error) = &sent {
            self.fail_turn(&native, &error.to_string());
        }
        self.submitted(&native, &settled);
        if failed {
            return sent.map_err(StartError::Send);
        }
        self.accept(&native).await;
        Ok(())
    }

    /// A wake that OpenCode has not been seen to run, as after a message it
    /// only keeps: it is waited for, then given up.
    async fn undecided_wake(&self, native: &str) {
        let asked = {
            let state = self.lock();
            let wake = state.threads.get(native).and_then(|it| it.wake.as_ref());
            wake.filter(|wake| !wake.offered)
                .map(|wake| (wake.id, wake.admitted.subscribe()))
        };
        let Some((id, mut admitted)) = asked else {
            return;
        };
        let clock = &*self.instance.host.env.clock;
        let known = admitted.wait_for(Option::is_some);
        if talia_prims::timeout(clock, CONFIRM, known).await.is_none() {
            self.lock().drop_wake(native, id);
        }
    }

    /// Handles what a wake held, as the turn that took it. What follows the
    /// turn's end is a later result and starts a wake of its own.
    async fn replay(
        self: &Arc<Self>,
        native: &str,
        turn: &ProviderTurnId,
        events: Vec<Value>,
        inherited: bool,
    ) {
        for event in events {
            let live = self.turn_of(native).is_some_and(|(it, _)| it == *turn);
            if live {
                let own = super::wake::session_of(&event) == Some(native);
                self.handle(&event, inherited && own).await;
            } else {
                self.accept_event(&event).await;
            }
        }
    }

    /// Waits for what OpenCode was doing of its own. False when the turn was
    /// stopped or has ended meanwhile: its prompt is not sent.
    async fn prior_wake_over(&self, native: &str) -> bool {
        let waits = {
            let state = self.lock();
            let turn = state.threads.get(native).and_then(|it| it.turn.as_ref());
            turn.and_then(|turn| {
                let prior = turn.prior_wake.as_ref()?;
                Some((turn.id.clone(), prior.subscribe()))
            })
        };
        let Some((id, mut waits)) = waits else {
            return true;
        };
        let _ = waits.wait_for(|over| *over).await;
        let mut state = self.lock();
        let turn = state
            .threads
            .get_mut(native)
            .and_then(|it| it.turn.as_mut());
        turn.filter(|turn| turn.id == id).is_some_and(|turn| {
            turn.prior_wake = None;
            !turn.interrupted
        })
    }

    /// The request that submitted a prompt is over.
    fn submitted(&self, native: &str, settled: &watch::Sender<bool>) {
        if let Some(thread) = self.lock().threads.get_mut(native)
            && let Some(turn) = thread.turn.as_mut()
            && turn.settled.same_channel(settled)
        {
            turn.submitting = false;
        }
        settled.send_replace(true);
    }

    /// The server took the prompt.
    async fn accept(self: &Arc<Self>, native: &str) {
        let reconcile = {
            let mut state = self.lock();
            let turn = state
                .threads
                .get_mut(native)
                .and_then(|it| it.turn.as_mut());
            turn.filter(|turn| !turn.interrupted).and_then(|turn| {
                (turn.admission.advance(Signal::Accepted) == Action::ReconcileIdle)
                    .then_some(turn.admission.generation)
            })
        };
        if let Some(generation) = reconcile {
            let of = super::events::Reconcile {
                native: native.to_owned(),
                generation,
            };
            tokio::spawn(Arc::clone(self).reconcile(of));
        }
    }

    async fn steer_of(self: &Arc<Self>, input: &SteerTurn) -> Result<(), StartError> {
        let native = self.native_id(&input.provider_thread)?;
        let running = |state: &State| {
            let turn = state.threads.get(&native)?.turn.as_ref()?;
            (turn.id == input.provider_turn_id && !turn.interrupted).then(|| {
                let waits = turn.submitting.then(|| turn.settled.subscribe());
                (turn.selection.model.to_string(), waits)
            })
        };
        let gone = || StartError::Adapter(self.not_active(&input.provider_turn_id));
        let (model, _) = running(&self.lock()).ok_or_else(gone)?;
        if parse_model(&model).is_none() {
            return Err(self
                .protocol(format!(
                    "OpenCode model '{model}' must use provider/model format"
                ))
                .into());
        }
        let parts = self.parts(&input.message).await;
        if parts.is_empty() {
            return Err(self
                .protocol("OpenCode steering requires text or an attachment")
                .into());
        }
        let mut random = [0_u8; 28];
        getrandom::fill(&mut random).map_err(|error| self.protocol(error.to_string()))?;
        // One prompt is submitted at a time.
        loop {
            let waits = running(&self.lock()).ok_or_else(gone)?.1;
            let Some(mut waits) = waits else {
                break;
            };
            if waits.wait_for(|over| *over).await.is_err() {
                break;
            }
        }
        let cancel = CancellationToken::new();
        let (settled, _) = watch::channel(false);
        let (message_id, generation) = {
            let mut state = self.lock();
            let now = self.instance.host.env.now().epoch_millis();
            running(&state).ok_or_else(gone)?;
            let message_id = state.message_id(now, random);
            let thread = state.threads.get_mut(&native).ok_or_else(gone)?;
            let generation = thread.next_generation;
            thread.next_generation += 1;
            let turn = thread.turn.as_mut().ok_or_else(gone)?;
            if !turn.admission.pending {
                turn.uncertain = false;
            }
            turn.admission = Admission {
                generation,
                pending: true,
                status_sequence: turn.admission.status_sequence,
                ..Admission::default()
            };
            turn.admission_message = Some(message_id.clone());
            turn.usage.prompts.insert(message_id.clone());
            turn.settled = settled.clone();
            turn.cancel = cancel.clone();
            turn.submitting = true;
            (message_id, generation)
        };
        let sent = self
            .submit(&native, &message_id, parts, &input.message.text, &cancel)
            .await;
        if sent.is_err() {
            // Only an answer, or a request that never left, says the prompt
            // was not taken.
            let rejected = matches!(&sent, Err(SendError::Server(error)) if error.status.is_some());
            // Some: what the prompt is to the turn now.
            let taken = {
                let mut state = self.lock();
                let turn = state
                    .threads
                    .get_mut(&native)
                    .and_then(|it| it.turn.as_mut());
                let current = turn.filter(|turn| {
                    !turn.interrupted
                        && turn.admission.pending
                        && turn.admission.generation == generation
                });
                current.map(|turn| {
                    let refused = rejected && !turn.uncertain;
                    turn.uncertain |= !refused;
                    refused
                })
            };
            match taken {
                Some(true) => {
                    let of = super::events::Reconcile {
                        native: native.clone(),
                        generation,
                    };
                    tokio::spawn(Arc::clone(self).reconcile(of));
                }
                Some(false) => self.accept(&native).await,
                None => {}
            }
        }
        self.submitted(&native, &settled);
        sent.map_err(StartError::Send)?;
        self.accept(&native).await;
        Ok(())
    }

    async fn interrupt_of(&self, input: &InterruptTurn) -> Result<(), AdapterError> {
        let native = self.native_id(&input.provider_thread)?;
        let _lifecycle = self.lifecycle.lock().await;
        if input.request_runtime_restart {
            let idle = {
                let state = self.lock();
                let thread = state.threads.get(&native);
                thread
                    .filter(|it| it.turn.is_none())
                    .and_then(|it| it.wake.as_ref().map(|wake| wake.id))
            };
            if let Some(wake) = idle {
                self.cancel_wake(&native, wake).await;
                return Ok(());
            }
        }
        let waits = {
            let mut state = self.lock();
            if !state.threads.contains_key(&native) {
                if !input.request_runtime_restart {
                    return Err(
                        self.protocol(format!("OpenCode session {native} is not registered"))
                    );
                }
                None
            } else {
                let thread = state.threads.get_mut(&native);
                let Some(thread) = thread else {
                    return Ok(());
                };
                match thread.turn.as_mut() {
                    None if input.request_runtime_restart => None,
                    Some(turn) if turn.id == input.provider_turn_id => {
                        turn.interrupted = true;
                        turn.cancel.cancel();
                        // Taken, so that the abort's idle ends the turn.
                        if let Some(prior) = turn.prior_wake.take() {
                            prior.send_replace(true);
                        }
                        let pending = turn.admission.pending;
                        turn.admission.pending = false;
                        turn.admission.generation = thread.next_generation;
                        thread.next_generation += 1;
                        pending.then(|| turn.settled.subscribe())
                    }
                    _ => return Err(self.not_active(&input.provider_turn_id)),
                }
            }
        };
        let clock = &*self.instance.host.env.clock;
        if let Some(mut waits) = waits {
            // A request that hangs must not hold up Stop.
            let _ = talia_prims::timeout(clock, CONFIRM, waits.wait_for(|over| *over)).await;
        }
        let path = format!("/session/{native}/abort");
        let abort = self.client.post(&path, None);
        let failed = match talia_prims::timeout(clock, CONFIRM, abort).await {
            Some(Ok(_)) => None,
            Some(Err(error)) => Some(AdapterError::Interrupt {
                driver: self.driver().clone(),
                thread: input.provider_thread.id.clone(),
                turn: input.provider_turn_id.clone(),
                cause: cause(error),
            }),
            None => Some(AdapterError::InterruptTimeout {
                driver: self.driver().clone(),
                thread: input.provider_thread.id.clone(),
                turn: input.provider_turn_id.clone(),
                timeout_ms: 10_000,
            }),
        };
        let mut refused = None;
        if let Some(failed) = failed {
            let mut state = self.lock();
            let turn = state
                .threads
                .get_mut(&native)
                .and_then(|it| it.turn.as_mut());
            // A turn that ended anyway was stopped.
            if let Some(turn) = turn {
                turn.interrupted = false;
                refused = Some(failed);
            }
        }
        // Subagents go on by themselves, whatever that abort came to.
        let below = abort_descendants(self, &native);
        let below = talia_prims::timeout(clock, Duration::from_secs(15), below).await;
        self.update(|state, out| state.interrupt_subagents(&native, out));
        if let Some(refused) = refused {
            return Err(refused);
        }
        let below = below.unwrap_or_else(|| {
            Err(ClientError {
                message: "OpenCode's subagents did not stop in time.".to_owned(),
                status: None,
            })
        });
        below.map_err(|error| AdapterError::Interrupt {
            driver: self.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: input.provider_turn_id.clone(),
            cause: cause(error),
        })
    }

    async fn respond_of(&self, input: &RequestResponse) -> Result<(), StartError> {
        let asked = {
            let state = self.lock();
            let found = state
                .requests
                .iter()
                .find(|(_, it)| it.id == input.request_id);
            found.map(|(native, pending)| (native.clone(), pending.asked.clone()))
        };
        let Some((native, asked)) = asked else {
            return Err(self
                .protocol(format!("No pending OpenCode request {}", input.request_id))
                .into());
        };
        let (path, body) = match &asked {
            Asked::Question(request) => {
                let Some(answers) = &input.answers else {
                    return Err(self
                        .protocol(format!(
                            "OpenCode question request {} requires answers",
                            input.request_id
                        ))
                        .into());
                };
                let answers = question_answers(request, answers);
                (
                    format!("/question/{native}/reply"),
                    json!({"answers": answers}),
                )
            }
            Asked::Permission(_) => {
                let Some(decision) = input.decision else {
                    return Err(self
                        .protocol(format!(
                            "OpenCode approval request {} requires a decision",
                            input.request_id
                        ))
                        .into());
                };
                (
                    format!("/permission/{native}/reply"),
                    json!({"reply": permissions::reply(decision)}),
                )
            }
        };
        let sent = self.client.post(&path, Some(&body));
        let clock = &*self.instance.host.env.clock;
        match talia_prims::timeout(clock, CONFIRM, sent).await {
            Some(result) => result.map(|_| ()).map_err(StartError::Server),
            None => Err(self
                .protocol("OpenCode did not take the answer in time")
                .into()),
        }
    }
}

/// Why a turn could not be started, steered or answered.
#[derive(Debug, thiserror::Error)]
enum StartError {
    #[error(transparent)]
    Adapter(#[from] AdapterError),
    #[error(transparent)]
    Server(#[from] ClientError),
    #[error(transparent)]
    Send(SendError),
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
        &self.shared.opened
    }

    fn features(&self) -> SessionFeatures {
        SessionFeatures {
            resume_turn: true,
            compact: true,
            ..SessionFeatures::default()
        }
    }

    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        let thread = input.thread_id.clone();
        let result: Result<_, ThreadError> = self.shared.ensure(input).await;
        result.map_err(|error| AdapterError::EnsureThread {
            driver: self.shared.driver().clone(),
            thread,
            cause: cause(error),
        })
    }

    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        let thread = input.provider_thread.id.clone();
        let result = self.shared.resume(input).await;
        result.map_err(|error| AdapterError::ResumeThread {
            driver: self.shared.driver().clone(),
            session: self.shared.session_id.clone(),
            thread,
            cause: cause(error),
        })
    }

    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        let result = self.shared.start_turn_of(&input).await;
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

    fn prepares_compaction(&self) -> bool {
        true
    }

    async fn compaction_threshold(&self, native_thread_id: &str) -> Option<u64> {
        self.shared.compaction_threshold_of(native_thread_id)
    }

    async fn prepare_compaction(
        &self,
        thread: &ProviderThread,
        selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        self.shared.prepare_copy(thread, selection).await
    }

    async fn apply_prepared_compaction(
        &self,
        thread: &ProviderThread,
        prepared: &PreparedCompaction,
        selection: &ModelSelection,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        self.shared.apply_copy(thread, prepared, selection).await
    }

    async fn discard_prepared_compaction(&self, prepared: &PreparedCompaction) {
        self.shared.discard_copy(prepared, true).await;
    }

    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        let result = self.shared.steer_of(&input).await;
        result.map_err(|error| AdapterError::Steer {
            driver: self.shared.driver().clone(),
            thread: input.provider_thread.id.clone(),
            turn: input.provider_turn_id.clone(),
            cause: cause(error),
        })
    }

    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        self.shared.interrupt_of(&input).await
    }

    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        let result = self.shared.respond_of(&input).await;
        result.map_err(|error| AdapterError::RespondToRequest {
            driver: self.shared.driver().clone(),
            request: input.request_id.clone(),
            cause: cause(error),
        })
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

    async fn has_background_work(&self, _thread: Option<&ProviderThread>) -> bool {
        let state = self.shared.lock();
        let mut wakes = state.threads.values().filter_map(|it| it.wake.as_ref());
        !state.busy.is_empty() || wakes.any(|wake| wake.offered)
    }

    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        let result = self.shared.roll_back(&input).await;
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
        close(&self.shared).await;
    }
}
