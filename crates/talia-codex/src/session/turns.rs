//! A turn: its start, and what is said to it while it runs.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_claude::old_names::Told;
use talia_claude::prompt::{PromptError, attachment_path, text_with_attachments, with_images};
use talia_claude::skills::with_dollar_signs;
use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relation;
use talia_model::*;
use talia_provider::{AdapterError, StartTurn, SteerTurn, TurnMessage};
use talia_rules::parse_goal_command;

use super::goals::with_goal;
use super::{DEADLINE, Failed, Shared, required_native_id};
use crate::adapter::{driver, protocol};
use crate::audio::Clips;
use crate::events::{PendingSteer, Permit};
use crate::old_names;
use crate::params::{is_name_taken, turn_params, turn_trigger};

const TITLE_TAKEN: &str = "An MCP server has talia's name";
const NAME_TAKEN: &str = "Your Codex configuration has an MCP server called `talia` or `talia-direct`, which are the names of talia's own. Yours is switched off in talia's threads. Give it another name in Codex's `config.toml` to use it here.";
const TITLE_CONFIG_UNREAD: &str = "Codex did not read its configuration";
const TITLE_OLD_NAMES: &str = "Talia's tools have new names";

impl Shared {
    /// What the person has to know of hooks and agents that wait for talia's
    /// tools by their old names. Looked for once in each folder.
    async fn old_names(&self, turn: &StartTurn) -> Told {
        let cwd = turn.runtime_policy.cwd.clone();
        if self.lock().searched.contains(&cwd) {
            return Told::default();
        }
        let layout = &self.adapter.instance.home;
        let codex_home = layout.effective().unwrap_or(&layout.shared).to_owned();
        let (home, memory) = (self.adapter.host.home.clone(), self.told_names());
        let read = tokio::task::spawn_blocking(move || {
            let mut told = old_names::read(&codex_home, &home, cwd.as_deref());
            told.only_new(&memory);
            told
        });
        let mut told = read.await.unwrap_or_default();
        // A person may never look at the thread of a subagent.
        let relation = turn.app_thread.lineage.relationship_to_parent;
        told.is_kept = relation != Some(Relation::Subagent);
        told
    }

    /// Where it is kept what the person was told of old tool names.
    fn told_names(&self) -> PathBuf {
        let attachments = &self.adapter.host.attachments_dir;
        attachments.with_file_name("old-tool-names-told.json")
    }

    /// `toCodexInput`. `model`: whether it hears audio decides what it is given.
    pub(super) async fn input(
        &self,
        message: &TurnMessage,
        model: &str,
    ) -> Result<Vec<Value>, Failed> {
        let text = with_dollar_signs(&message.text);
        let attachments = message.attachments.clone();
        let dir = self.adapter.host.attachments_dir.clone();
        let hears = self.hears(model);
        let read =
            tokio::task::spawn_blocking(move || input_items(&text, &attachments, &dir, hears));
        let read = read
            .await
            .map_err(|error| protocol(format!("Reading the message failed: {error}")))?;
        let input = read.map_err(|error| AdapterError::Protocol {
            driver: driver(),
            detail: error.to_string(),
            reason: Some("attachment_unreadable"),
            payload: None,
            cause: Some(Arc::new(error)),
        })?;
        let Some(input) = input else {
            return Err(protocol("Turn requires non-empty text or attachments.").into());
        };
        Ok(input)
    }

    /// OpenAI takes no audio with a shared subscription.
    fn hears(&self, model: &str) -> bool {
        let hears = |it: &Value| it["slug"] == model && it["supportsAudioInput"] == true;
        !self.adapter.shares() && self.adapter.models().iter().any(hears)
    }

    /// Stops a turn of an earlier run that is still open here: a Stop can end a
    /// run before the server has read that its turn began. Codex answers a
    /// prompt during a turn with that turn, which refuses every later message.
    /// Upstream refuses too; here the thread goes on.
    async fn end_orphan(self: &Arc<Self>, input: &StartTurn) {
        let message = &input.message;
        // What Codex begins by itself goes on with a turn, not after it.
        if message.created_by == "agent" && message.creation_source == "provider" {
            return;
        }
        let Some(native) = super::native_id(&input.provider_thread) else {
            return;
        };
        let (turn, roots, targets) = {
            let events = &mut self.lock().events;
            let Some(turn) = events.left_open(native, input) else {
                return;
            };
            let (roots, targets) = events.stopping(&turn, &input.provider_thread.id, false, &[]);
            (turn, roots, targets)
        };
        tracing::warn!(%turn, "Codex still had the turn of an earlier run; it is stopped");
        match self.stop_all(roots, targets).await {
            Ok(true) => {}
            // The new turn is refused if Codex answers it with this one.
            Ok(false) => tracing::warn!(%turn, "Codex did not end it in time"),
            Err(error) => tracing::warn!(%turn, ?error, "Codex refused to end it"),
        }
    }

    /// `startTurn`.
    pub(super) async fn start(self: &Arc<Self>, turn: StartTurn) -> Result<(), Failed> {
        let goes_on = turn.restart_continuation_of.is_some() || turn.resume;
        let message = &turn.message;
        let command = parse_goal_command(&message.text, &message.attachments);
        if let Some(command) = command.filter(|_| !goes_on) {
            return self.run_goal_command(turn, command).await;
        }
        self.check_retired()?;
        let native = required_native_id(&turn.provider_thread)?.to_owned();
        self.end_orphan(&turn).await;
        let has_goal = self.continues_load(&turn, &native).await?;
        if !goes_on && self.wakes_goal(&turn, &native).await? {
            let model = &turn.model_selection.model;
            let input = self.input(&turn.message, model).await?;
            self.activate_goal(turn, &native, input).await?;
        } else {
            self.retitle(&native, turn.app_thread.title.as_str()).await;
            let input = if turn.resume {
                Vec::new()
            } else {
                self.input(&turn.message, &turn.model_selection.model)
                    .await?
            };
            self.send_new(&native, turn, input, has_goal).await?;
        }
        // Until here Codex could still report the turn it started on the load.
        self.lock().events.goal_load_over(&native);
        Ok(())
    }

    pub(super) async fn send_new(
        self: &Arc<Self>,
        native: &str,
        turn: StartTurn,
        input: Vec<Value>,
        has_goal: bool,
    ) -> Result<(), Failed> {
        let turn = Arc::new(turn);
        let started = self.send(native, &turn, input, None, has_goal).await;
        if started.is_err() {
            self.lock().events.turn_refused(native, &turn);
        }
        started
    }

    /// `compactThread`: Codex starts a turn of its own for it.
    pub(super) async fn compact(self: &Arc<Self>, turn: StartTurn) -> Result<(), Failed> {
        let native = required_native_id(&turn.provider_thread)?.to_owned();
        self.end_orphan(&turn).await;
        self.adopt(&native, &turn.thread_id);
        let turn = Arc::new(turn);
        {
            let mut state = self.lock();
            state.events.prepare_turn(&native, &turn);
            state.events.turn_sent(&native, false);
        }
        let params = json!({ "threadId": native });
        let started = self.request("thread/compact/start", params).await;
        if started.is_err() {
            self.lock().events.turn_refused(&native, &turn);
        }
        started?;
        Ok(())
    }

    /// `startNativeTurn`. A second try has a `permit`. `has_goal`: the turn goes
    /// on with the goal of a run that a restart cut off, if that is still active.
    pub(super) async fn send(
        self: &Arc<Self>,
        native: &str,
        turn: &Arc<StartTurn>,
        mut input: Vec<Value>,
        permit: Option<&Permit>,
        has_goal: bool,
    ) -> Result<(), Failed> {
        self.adopt(native, &turn.thread_id);
        // The turn writes what an archive did not find.
        self.lock().archived.remove(native);
        let config = self.config(turn.runtime_policy.cwd.as_deref(), true);
        let config = self.permitted(permit, config).await??;
        if let Some(config) = &config {
            let refreshed = self.refresh(native, turn, config);
            self.permitted(permit, refreshed).await??;
        }
        let mcp = self.mcp(Some(&turn.thread_id));
        let models = self.adapter.models();
        let shares = self.adapter.shares();
        let name_taken = mcp.is_some() && is_name_taken(config.as_ref());
        let old = match mcp.is_some() {
            true => self.old_names(turn).await,
            false => Told::default(),
        };
        let knows_old_names = self.lock().old_names.contains(native);
        let mut params = turn_params(
            native,
            turn,
            &models,
            mcp.as_deref(),
            config.as_ref(),
            shares,
            knows_old_names,
        );
        let earlier = {
            let mut state = self.lock();
            let mode = turn.runtime_policy.runtime_mode;
            // What was allowed counts for the mode it was allowed in.
            if state.allowed.get(native).is_some_and(|(of, _)| *of != mode) {
                state.allowed.remove(native);
            }
            match params.get("additionalContext").and_then(Value::as_object) {
                Some(context) => state.context.insert(native.to_owned(), context.clone()),
                None => state.context.remove(native),
            };
            state.events.prepare_turn(native, turn)
        };
        // A turn can start, and the goal can end or change, at any time before
        // this one is sent.
        let mut told: Option<String> = None;
        let without = input.clone();
        loop {
            // The prompt would join a turn that has not ended.
            let orphan = self.until(DEADLINE, |state| !state.events.has_orphan(native));
            if !self.permitted(permit, orphan).await? {
                return Err(protocol(
                    "Codex did not report the end of the previous turn within 2 minutes; the new turn was not started.",
                )
                .into());
            }
            let objective = {
                let mut state = self.lock();
                if state.events.has_orphan(native) {
                    continue;
                }
                let active = state.events.active_goal(native).filter(|_| has_goal);
                let objective = active.map(|goal| goal.objective.as_str().to_owned());
                if objective == told {
                    state.events.turn_sent(native, !input.is_empty());
                    break;
                }
                objective
            };
            input = match &objective {
                None => without.clone(),
                Some(objective) => {
                    let message = with_goal(&turn.message, objective);
                    self.input(&message, &turn.model_selection.model).await?
                }
            };
            told = objective;
        }
        if !input.is_empty() {
            if let Some(trigger) = turn_trigger(turn) {
                params.insert("turnTrigger".into(), json!(trigger));
            }
            if !turn.message.carried_steers.is_empty() {
                let id = json!(turn.message.message_id);
                params.insert("clientUserMessageId".into(), id);
            }
        }
        params.insert("input".into(), Value::Array(input));
        let answer = self.request("turn/start", Value::Object(params));
        let answer = self.answered(permit, answer).await?;
        let started = &answer["turn"];
        let Some(id) = started["id"].as_str() else {
            return Err(protocol("Codex started a turn without an id").into());
        };
        if self.lock().events.is_of_earlier_run(id, &earlier, turn) {
            return Err(protocol(
                "Codex returned a turn belonging to an earlier run. Stop the existing turn before retrying this message.",
            )
            .into());
        }
        self.update(|state, now| {
            let mut step = state.events.turn_accepted(native, started, now);
            if name_taken && !std::mem::replace(&mut state.told_name_taken, true) {
                let told = state
                    .events
                    .warn(id, "mcp-name-taken", TITLE_TAKEN, NAME_TAKEN, now);
                step.events.extend(told.events);
                step.actions.extend(told.actions);
            }
            let load = state.loads.get_mut(native).filter(|it| it.own.is_some());
            if load.is_some_and(|it| std::mem::take(&mut it.is_config_unread)) {
                let (key, title) = ("config-unread", TITLE_CONFIG_UNREAD);
                let told = state
                    .events
                    .warn(id, key, title, old_names::CONFIG_UNREAD, now);
                step.events.extend(told.events);
                step.actions.extend(told.actions);
            }
            // Not before: a turn that did not start has told nobody.
            state.searched.insert(turn.runtime_policy.cwd.clone());
            // The turn runs only now, and the model has said nothing yet.
            if let Some(text) = old.text() {
                let key = "old-tool-names";
                let told = state.events.warn(id, key, TITLE_OLD_NAMES, &text, now);
                step.events.extend(told.events);
                step.actions.extend(told.actions);
            }
            step
        });
        if old.is_kept && !old.found.is_empty() {
            let memory = self.told_names();
            let kept = tokio::task::spawn_blocking(move || old.remember(&memory));
            kept.await.ok();
        }
        Ok(())
    }

    /// `steerTurn`.
    pub(super) async fn steer(self: &Arc<Self>, input: &SteerTurn) -> Result<(), Failed> {
        let native = required_native_id(&input.provider_thread)?;
        self.while_open(|state| !state.events.is_trying_again(&input.provider_turn_id))
            .await;
        let steerable = self.lock().events.steerable(&input.provider_turn_id);
        let Some((_, turn)) = steerable else {
            return Err(protocol(format!(
                "Provider turn {} is not active and cannot be steered.",
                input.provider_turn_id
            ))
            .into());
        };
        self.apply_tier(native, input.model_selection.as_ref())
            .await;
        let model = self.lock().events.running_model(&input.provider_turn_id);
        let words = self.input(&input.message, &model).await?;
        // A steer takes no notes of its own, so new ones go as quoted input.
        let notes: Vec<_> = {
            let state = self.lock();
            let sent = state.context.get(native);
            let is_sent = |key: &str, text: &str| {
                sent.and_then(|sent| sent.get(key))
                    .is_some_and(|note| note["value"] == text)
            };
            { input.app_context.iter() }
                .filter(|note| !is_sent(&note.key, &note.text))
                .collect()
        };
        let quoted = notes.iter().map(|note| {
            let (key, text) = (&note.key, &note.text);
            json!({ "type": "text", "text": format!("<external_{key}>{text}</external_{key}>") })
        });
        let message: &MessageId = &input.message.message_id;
        let params = json!({
            "clientUserMessageId": message,
            "expectedTurnId": turn,
            "input": quoted.chain(words).collect::<Vec<_>>(),
            "threadId": native,
        });
        // Codex can record it before it answers.
        let steer = PendingSteer {
            thread: input.thread_id.clone(),
            run: input.run_id.clone(),
            message: message.clone(),
            words: Arc::new(input.message.clone()),
        };
        self.update(|state, _| state.events.steer_sent(&turn, message.as_str(), steer));
        let answer = self.client.request("turn/steer", Some(params)).await;
        if let Err(error) = answer {
            let requeued = input.requeued_if_unread;
            self.update(|state, _| {
                { &mut state.events }.steer_refused(&turn, message.as_str(), requeued)
            });
            return Err(error.into());
        }
        if !notes.is_empty() {
            let mut state = self.lock();
            let sent: &mut Map<_, _> = state.context.entry(native.to_owned()).or_default();
            for note in notes {
                let value = json!({ "kind": "untrusted", "value": note.text });
                sent.insert(note.key.clone(), value);
            }
        }
        Ok(())
    }
}

/// The items of a message; `None` when it says and holds nothing. Reads files.
fn input_items(
    text: &str,
    attachments: &[ChatAttachment],
    dir: &Path,
    hears: bool,
) -> Result<Option<Vec<Value>>, PromptError> {
    let text = text_with_attachments(text, attachments, dir);
    let mut input = Vec::new();
    if !text.is_empty() {
        input.push(json!({ "type": "text", "text": text }));
    }
    let mut clips = Clips::default();
    for attachment in attachments {
        match attachment {
            ChatAttachment::ChatImageAttachment(_) => {
                let (_, images) = with_images("", std::slice::from_ref(attachment), dir)?;
                let images = images.into_iter();
                input.extend(images.map(|url| json!({ "type": "image", "url": url })));
            }
            ChatAttachment::ChatFileAttachment(_) if hears => {
                if let Some(path) = attachment_path(attachment, dir)
                    && clips.take(&path)
                {
                    input.push(json!({ "type": "localAudio", "path": path }));
                }
            }
            _ => {}
        }
    }
    // Audio is sent only when every clip, and the request as a whole, fit.
    if !clips.fit() {
        input.retain(|item| item["type"] != "localAudio");
        return Ok(Some(input));
    }
    Ok((!input.is_empty()).then_some(input))
}
