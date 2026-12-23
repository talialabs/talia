//! What a turn sends once it has begun (`submit` of `v2/adapter.ts`):
//! compaction, a command of OpenCode's, or the prompt.

use std::sync::Arc;

use hyper::Method;
use serde_json::{Value, json};
use talia_claude::prompt::{attachment_path, text_with_attachments, trim_message_text};
use talia_contracts::{ChatAttachment, OrchestrationV2ProviderFailureClass as FailureClass};
use talia_model::*;
use talia_prims::{js, timeout};
use talia_provider::{StartTurn, TurnMessage};
use talia_rules::{GoalCommand, parse_goal_command};
use tokio::sync::oneshot;

use super::history::COMMAND_CURSOR;
use super::turn::{End, Since};
use super::{ACTIVE_CHECK, INVENTORY, Shared, command_of, encoded, prompt_id};
use crate::v2::api::Failure;
use crate::version;

const UNCONFIRMED: &str = "T3 Code couldn't confirm how the OpenCode command ended.";

impl Shared {
    /// Whether the prompt of `turn` still has to be sent; from here on it is.
    fn sending(&self, native: &str, turn: &ProviderTurnId) -> bool {
        let mut state = self.lock();
        let running = state
            .threads
            .get_mut(native)
            .and_then(|it| it.turn.as_mut());
        match running {
            Some(running) if running.id == *turn && !running.interrupted => {
                running.unsent = false;
                true
            }
            _ => false,
        }
    }

    /// Undo and fork cut before a command at what the history held then.
    fn mark_command(&self, native: &str, turn: &ProviderTurnId, cursor: &str) {
        let mut state = self.lock();
        let running = state
            .threads
            .get_mut(native)
            .and_then(|it| it.turn.as_mut());
        if let Some(running) = running.filter(|it| it.id == *turn) {
            let id = format!("{COMMAND_CURSOR}{cursor}");
            let native = json!({"driver": self.driver(), "nativeId": id, "strength": "weak"});
            running.record.insert("nativeTurnRef".to_owned(), native);
        }
    }

    /// Ends `turn` as done, or as stopped when a Stop was asked for, unless it
    /// has ended meanwhile.
    fn settle(&self, native: &str, turn: &ProviderTurnId) {
        self.update(|state, out| {
            let thread = state.threads.get(native);
            let running = thread.and_then(|it| it.turn.as_ref());
            let Some(running) = running.filter(|it| it.id == *turn) else {
                return;
            };
            let end = if running.interrupted {
                End::Interrupted
            } else {
                End::Completed
            };
            state.finish(out, native, end);
        });
    }

    pub(super) async fn submit(
        self: &Arc<Self>,
        native: &str,
        turn: &ProviderTurnId,
        input: &StartTurn,
        directory: &str,
    ) -> Result<(), Failure> {
        let session = format!("/api/session/{}", encoded(native));
        let id = prompt_id(native, input);
        let text = js::trim(&input.message.text).to_owned();
        let bare = input.message.attachments.is_empty();
        let probed = self.instance.probed_version().unwrap_or_default();
        let goal = version::native_goals(&probed)
            .then(|| parse_goal_command(&input.message.text, &input.message.attachments))
            .flatten();
        if goal == Some(GoalCommand::Show) {
            if self.sending(native, turn) {
                self.read_goal(native).await;
                self.settle(native, turn);
            }
            return Ok(());
        }
        if bare && text == "/compact" {
            if self.sending(native, turn) {
                let path = format!("{session}/compact");
                self.call(Method::POST, &path, Some(json!({ "id": id })))
                    .await?;
            }
            return Ok(());
        }
        if bare && let Some((name, rest)) = command_of(&text) {
            let api = self.api();
            let listed = api.list("/api/command", Some(directory));
            let listed = timeout(&*self.instance.host.env.clock, INVENTORY, listed).await;
            let listed = listed.and_then(Result::ok).unwrap_or_default();
            if listed.iter().any(|command| command["name"] == name) {
                let body = json!({ "name": name, "text": rest });
                let ends = matches!(goal, Some(GoalCommand::Pause | GoalCommand::Clear));
                return self.command(native, turn, body, ends).await;
            }
        }
        let skills = self.skills_mentioned(directory, &text).await;
        let (text, files) = self.prompt(&input.message).await;
        if !self.sending(native, turn) {
            return Ok(());
        }
        let mut body = json!({ "id": id, "text": text });
        if !files.is_empty() {
            body["files"] = Value::Array(files);
        }
        if !skills.is_empty() {
            body["skills"] = Value::Array(skills);
        }
        let path = format!("{session}/prompt");
        self.call(Method::POST, &path, Some(body)).await?;
        Ok(())
    }

    /// The newest message of the session, and whether there are older ones.
    async fn newest(&self, native: &str) -> Result<Value, Failure> {
        let path = format!(
            "/api/session/{}/message?order=desc&limit=1",
            encoded(native)
        );
        self.api().get(&path).await
    }

    /// Whether the session's history shows that something ran after `before`.
    async fn ran_since(&self, native: &str, before: Option<&str>) -> Result<bool, Failure> {
        let path = format!("/api/session/{}/message", encoded(native));
        let mut query = "order=desc&limit=20".to_owned();
        loop {
            let page = self.api().get(&format!("{path}?{query}")).await?;
            for message in page["data"].as_array().into_iter().flatten() {
                if message["id"].as_str() == before {
                    return Ok(false);
                }
                let kind = message["type"].as_str();
                if matches!(kind, Some("user" | "assistant" | "idle")) {
                    return Ok(true);
                }
            }
            let Some(next) = page["cursor"]["next"].as_str() else {
                return Ok(false);
            };
            query = format!("cursor={}&limit=20", encoded(next));
        }
    }

    /// A command of OpenCode's. Its reply waits for the whole execution, which
    /// may ask questions of this turn, so the turn goes on once it starts. A
    /// command that never prompts the model starts none: its reply, or the
    /// history, says how the turn ended. `ends`: the command only changes the
    /// goal.
    async fn command(
        self: &Arc<Self>,
        native: &str,
        turn: &ProviderTurnId,
        body: Value,
        ends: bool,
    ) -> Result<(), Failure> {
        let path = format!("/api/session/{}/command", encoded(native));
        let newest = self.newest(native).await?;
        let before = newest["data"][0]["id"].as_str().map(str::to_owned);
        if !self.sending(native, turn) {
            return Ok(());
        }
        if let Some(running) = self.lock().turn_mut(native, turn) {
            let after = before.clone().map(Since::After);
            running.began = Some(after.unwrap_or(Since::Start));
        }
        // OpenCode gives a command's prompt no id of ours: the turn records
        // where the history was.
        let previous = newest["cursor"]["previous"].as_str();
        if previous.is_some() || before.is_none() {
            self.mark_command(native, turn, previous.unwrap_or_default());
        }
        if ends {
            match self.call(Method::POST, &path, Some(body)).await {
                // Pausing or clearing a goal there is none of changes nothing.
                Err(Failure::Refused { body, .. })
                    if body["_tag"] == "CommandExecutionError"
                        && body["message"] == "No goal is set." => {}
                Err(error) => return Err(error),
                Ok(_) => {}
            }
            self.settle(native, turn);
            return Ok(());
        }
        let (starts, started) = oneshot::channel();
        if let Some(thread) = self.lock().threads.get_mut(native) {
            thread.command_start = Some(starts);
        }
        let (replies, reply) = oneshot::channel();
        let api = self.api();
        tokio::spawn(async move {
            let sent = api.send(Method::POST, &path, Some(&body)).await;
            if let Err(Err(error)) = replies.send(sent) {
                tracing::warn!(%error, "an OpenCode command failed after it started");
            }
        });
        let reply = tokio::select! {
            biased;
            // Once it has started, the execution's events end the turn.
            Ok(()) = started => return Ok(()),
            reply = reply => reply,
        };
        if let Some(thread) = self.lock().threads.get_mut(native) {
            thread.command_start = None;
        }
        reply.unwrap_or(Err(Failure::Unreachable))?;
        let idle = || {
            let state = self.lock();
            state.runs(native, turn) && !state.threads.get(native).is_some_and(|it| it.busy)
        };
        if !idle() {
            return Ok(());
        }
        let clock = &*self.instance.host.env.clock;
        let checked = async {
            let api = self.api();
            let running = timeout(clock, ACTIVE_CHECK, api.get("/api/session/active"));
            let running = running.await.ok_or(Failure::Slow)??;
            if running["data"].get(native).is_some() {
                return Ok::<_, Failure>(true);
            }
            let ran = timeout(
                clock,
                ACTIVE_CHECK,
                self.ran_since(native, before.as_deref()),
            );
            ran.await.ok_or(Failure::Slow)?
        };
        match checked.await {
            // Its events are still to come.
            Ok(true) => {}
            Ok(false) => {
                if idle() {
                    self.settle(native, turn);
                }
            }
            // Its outcome is unknown, so the turn fails; an end that still
            // comes is not the next turn's.
            Err(error) => {
                tracing::warn!(%error, "could not check how an OpenCode command ended");
                if idle() {
                    self.update(|state, out| {
                        let thread = state.threads.get(native);
                        let running = thread.and_then(|it| it.turn.as_ref());
                        let interrupted = running.is_some_and(|it| it.interrupted);
                        state.mark_unsettled(native);
                        let end = if interrupted {
                            End::Interrupted
                        } else {
                            End::failed(UNCONFIRMED, FailureClass::ProviderError)
                        };
                        state.finish(out, native, end);
                    });
                }
            }
        }
        Ok(())
    }

    /// The text with the paths of its attachments, and the images OpenCode
    /// reads itself.
    pub(super) async fn prompt(&self, message: &TurnMessage) -> (String, Vec<Value>) {
        let dir = self.instance.host.attachments_dir.clone();
        let text = message.text.clone();
        let attachments = message.attachments.clone();
        // A server somebody else runs may not share the attachments' folder.
        let external = self.external;
        let read = tokio::task::spawn_blocking(move || {
            let text = text_with_attachments(&text, &attachments, &dir);
            let text = trim_message_text(&text).to_owned();
            let files = attachments
                .iter()
                .filter(|_| !external)
                .filter_map(|item| {
                    let ChatAttachment::ChatImageAttachment(image) = item else {
                        return None;
                    };
                    let path = attachment_path(item, &dir).filter(|path| path.exists())?;
                    let url = url::Url::from_file_path(path).ok()?;
                    Some(json!({ "uri": url.as_str(), "name": image.name }))
                })
                .collect();
            (text, files)
        });
        read.await.unwrap_or_default()
    }
}
