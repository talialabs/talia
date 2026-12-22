//! A turn: its start, and what is said to it while it runs.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_claude::skills::with_dollar_signs;
use talia_model::*;
use talia_provider::{AdapterError, StartTurn, SteerTurn, TurnMessage};

use super::{DEADLINE, Failed, Shared, required_native_id};
use crate::adapter::{driver, protocol};
use crate::events::{PendingSteer, Permit};
use crate::params::{turn_params, turn_trigger};

impl Shared {
    /// `toCodexInput`.
    async fn input(&self, message: &TurnMessage) -> Result<Vec<Value>, Failed> {
        let text = with_dollar_signs(&message.text);
        let attachments = message.attachments.clone();
        let dir = self.adapter.host.attachments_dir.clone();
        let read = tokio::task::spawn_blocking(move || {
            talia_claude::prompt::with_images(&text, &attachments, &dir)
        });
        let read = read
            .await
            .map_err(|error| protocol(format!("Reading the message failed: {error}")))?;
        let (text, images) = read.map_err(|error| AdapterError::Protocol {
            driver: driver(),
            detail: error.to_string(),
            reason: Some("attachment_unreadable"),
            payload: None,
            cause: Some(Arc::new(error)),
        })?;
        let mut input = Vec::new();
        if !text.is_empty() {
            input.push(json!({ "type": "text", "text": text }));
        }
        let images = images.into_iter();
        input.extend(images.map(|url| json!({ "type": "image", "url": url })));
        if input.is_empty() {
            return Err(protocol("Turn requires non-empty text or attachments.").into());
        }
        Ok(input)
    }

    /// `startTurn`.
    pub(super) async fn start(self: &Arc<Self>, turn: StartTurn) -> Result<(), Failed> {
        self.check_retired()?;
        let native = required_native_id(&turn.provider_thread)?.to_owned();
        self.retitle(&native, turn.app_thread.title.as_str()).await;
        let input = if turn.resume {
            Vec::new()
        } else {
            self.input(&turn.message).await?
        };
        let turn = Arc::new(turn);
        let started = self.send(&native, &turn, input, None).await;
        if started.is_err() {
            self.lock().events.turn_refused(&native, &turn);
        }
        started
    }

    /// `compactThread`: Codex starts a turn of its own for it.
    pub(super) async fn compact(self: &Arc<Self>, turn: StartTurn) -> Result<(), Failed> {
        let native = required_native_id(&turn.provider_thread)?.to_owned();
        self.adopt(&native, &turn.thread_id);
        let turn = Arc::new(turn);
        {
            let mut state = self.lock();
            state.events.prepare_turn(&native, &turn, false);
            state.events.turn_sent(&native);
        }
        let params = json!({ "threadId": native });
        let started = self.request("thread/compact/start", params).await;
        if started.is_err() {
            self.lock().events.turn_refused(&native, &turn);
        }
        started?;
        Ok(())
    }

    /// `startNativeTurn`. A second try has a `permit`.
    pub(super) async fn send(
        self: &Arc<Self>,
        native: &str,
        turn: &Arc<StartTurn>,
        input: Vec<Value>,
        permit: Option<&Permit>,
    ) -> Result<(), Failed> {
        self.adopt(native, &turn.thread_id);
        let config = self.config(turn.runtime_policy.cwd.as_deref(), true);
        let config = self.permitted(permit, config).await??;
        let mcp = self.mcp(Some(&turn.thread_id));
        let models = self.adapter.models();
        let shares = self.adapter.shares();
        let mut params = turn_params(
            native,
            turn,
            &models,
            mcp.as_deref(),
            config.as_ref(),
            shares,
        );
        let has_prompt = !input.is_empty();
        {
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
            state.events.prepare_turn(native, turn, has_prompt);
        }
        params.insert("input".into(), Value::Array(input));
        if has_prompt {
            if let Some(trigger) = turn_trigger(turn) {
                params.insert("turnTrigger".into(), json!(trigger));
            }
            if !turn.message.carried_steers.is_empty() {
                let id = json!(turn.message.message_id);
                params.insert("clientUserMessageId".into(), id);
            }
        }
        // The prompt would join a turn that has not ended.
        let orphan = self.until(DEADLINE, |state| !state.events.has_orphan(native));
        if !self.permitted(permit, orphan).await? {
            return Err(protocol(
                "Codex did not report the end of the previous turn within 2 minutes; the new turn was not started.",
            )
            .into());
        }
        self.lock().events.turn_sent(native);
        let answer = self.request("turn/start", Value::Object(params));
        let answer = self.answered(permit, answer).await?;
        let started = &answer["turn"];
        if started["id"].as_str().is_none() {
            return Err(protocol("Codex started a turn without an id").into());
        }
        self.update(|state, now| state.events.turn_accepted(native, started, now));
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
        let words = self.input(&input.message).await?;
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
