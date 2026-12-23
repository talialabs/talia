//! Undo, fork and reading a thread (`rollbackThread`, `forkThread`,
//! `readThreadSnapshot`, `adapter.ts`). OpenCode cuts a session itself: the
//! messages from a turn's prompt on are staged for removal and then removed.
//! A fork is a copy of the session that ends before a prompt.

use std::sync::Arc;

use hyper::Method;
use serde_json::{Value, json};
use talia_model::*;
use talia_prims::timeout;
use talia_provider::{
    AdapterError, ForkThread, ResumeThread, RollbackTarget, RollbackThread, ThreadSnapshot,
};
use tokio::sync::oneshot;

use super::turn::End;
use super::{CONFIRM, Shared, encoded};
use crate::session::{patched, record, time};
use crate::v2::api::Failure;

/// Before the id of a turn that ran a command: OpenCode names no prompt then,
/// so the turn records where the history was.
pub(super) const COMMAND_CURSOR: &str = "command-cursor:";
const NO_BOUNDARY: &str =
    "T3 Code could not locate the exact turn boundary in this OpenCode conversation.";

/// Why history could not be read or changed.
#[derive(Debug, thiserror::Error)]
pub(super) enum HistoryError {
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Failed(#[from] Failure),
    #[error(transparent)]
    Adapter(#[from] AdapterError),
}

#[derive(Clone, Copy, PartialEq)]
enum Verb {
    RollBack,
    Fork,
}

impl std::fmt::Display for Verb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::RollBack => "roll back",
            Self::Fork => "fork",
        })
    }
}

/// What OpenCode calls the prompt or the place a turn began with.
fn native_id(turn: &ProviderTurn) -> Option<&str> {
    let native = turn.native_turn_ref.as_ref()?;
    native.native_id.as_ref().map(|id| id.as_str())
}

/// The turns of `thread` after `kept`, the oldest first, that left something
/// in the history of the session.
fn turns_after<'a>(
    turns: &'a [ProviderTurn],
    thread: &ProviderThreadId,
    kept: Option<&ProviderTurn>,
) -> Vec<&'a ProviderTurn> {
    let last = kept.map_or(0, |turn| turn.ordinal);
    let mut after: Vec<&ProviderTurn> = turns
        .iter()
        .filter(|turn| turn.provider_thread_id == *thread && turn.ordinal > last)
        .filter(|turn| {
            // A prompt that was dropped is not there, and a wake of the
            // session by itself had none.
            let dropped =
                serde_json::to_value(turn).is_ok_and(|turn| turn["promptDropped"] == true);
            !dropped && !native_id(turn).is_some_and(|id| id.contains(":wake:"))
        })
        .collect();
    after.sort_by_key(|turn| turn.ordinal);
    after
}

/// The words of a message, when a user or the model said them.
fn said(message: &Value) -> Option<(&'static str, String)> {
    let (role, text) = match message["type"].as_str()? {
        "user" => ("user", message["text"].as_str()?.to_owned()),
        "assistant" => {
            let parts = message["content"].as_array()?.iter();
            let text = parts
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>();
            ("assistant", text.join("\n"))
        }
        _ => return None,
    };
    (!text.is_empty()).then_some((role, text))
}

impl Shared {
    /// A call that must not keep the session's gate for ever.
    async fn bounded(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Failure> {
        let call = self.call(method, path, body);
        let answer = timeout(&*self.instance.host.env.clock, CONFIRM, call).await;
        answer.unwrap_or(Err(Failure::Slow))
    }

    /// Nothing may run in history that is being cut or copied: it would be
    /// copied half written, or write into what was removed (`ensureQuiet`).
    async fn ensure_quiet(&self, native: &str, verb: Verb) -> Result<(), HistoryError> {
        let working = || {
            HistoryError::Refused(format!(
                "Cannot {verb} OpenCode session {native} while it is still working"
            ))
        };
        let (stopped, starts, busy_here, unsure) = {
            let state = self.lock();
            let beneath = state.threads.iter().any(|(id, thread)| {
                thread.child.is_some() && thread.turn.is_some() && state.root_of(id) == native
            });
            match state.threads.get(native) {
                None => (None, 0, false, true),
                Some(thread) => {
                    let stopped = thread.turn.as_ref().filter(|turn| turn.interrupted);
                    let stopped = stopped.map(|turn| turn.id.clone());
                    let busy = stopped.is_none() && (thread.turn.is_some() || thread.busy);
                    let busy = busy || (verb == Verb::RollBack && beneath);
                    (stopped, thread.starts, busy, thread.unsettled)
                }
            }
        };
        if busy_here {
            return Err(working());
        }
        // A stopped turn whose end was lost stays open here, so OpenCode's own
        // list says whether it still runs.
        if unsure || stopped.is_some() {
            let active = self.bounded(Method::GET, "/api/session/active", None);
            if active.await?["data"].get(native).is_some() {
                return Err(working());
            }
        }
        let Some(stopped) = stopped else {
            return Ok(());
        };
        self.update(|state, out| {
            let Some(thread) = state.threads.get_mut(native) else {
                return Ok(());
            };
            // A run that began during the check may be newer than the answer.
            if thread.starts != starts {
                return Err(working());
            }
            if thread.turn.as_ref().is_none_or(|turn| turn.id != stopped) {
                return Ok(());
            }
            // Its end may still come: it is not the next turn's.
            thread.unsettled = true;
            thread.unsettled_started = true;
            thread.busy = false;
            state.finish(out, native, End::Interrupted);
            Ok(())
        })
    }

    /// Whether the message is one a turn began with. Looked up by its id:
    /// listing a long history to find one prompt takes seconds.
    async fn is_prompt(&self, native: &str, message: &str) -> Result<bool, Failure> {
        let path = format!(
            "/api/session/{}/message/{}",
            encoded(native),
            encoded(message)
        );
        match self.bounded(Method::GET, &path, None).await {
            Ok(read) => Ok(matches!(
                read["data"]["type"].as_str(),
                Some("user" | "synthetic")
            )),
            Err(Failure::Refused { body, .. }) if body["_tag"] == "MessageNotFoundError" => {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// The first message that is not kept when the history ends after `kept`,
    /// or nothing when all of it is (`boundaryAfter`).
    async fn boundary_after(
        &self,
        native: &str,
        turns: &[ProviderTurn],
        thread: &ProviderThreadId,
        kept: Option<&ProviderTurn>,
        verb: Verb,
    ) -> Result<Option<String>, HistoryError> {
        for turn in turns_after(turns, thread, kept) {
            let id = native_id(turn);
            if let Some(cursor) = id.and_then(|id| id.strip_prefix(COMMAND_CURSOR)) {
                let query = match cursor {
                    "" => "order=asc&limit=1".to_owned(),
                    cursor => format!("cursor={}&limit=1", encoded(cursor)),
                };
                let path = format!("/api/session/{}/message?{query}", encoded(native));
                let page = self.bounded(Method::GET, &path, None).await?;
                return Ok(page["data"][0]["id"].as_str().map(str::to_owned));
            }
            let prompt = id.filter(|id| id.starts_with("msg_"));
            if let Some(prompt) = prompt
                && self.is_prompt(native, prompt).await?
            {
                return Ok(Some(prompt.to_owned()));
            }
            // A rewind can cut at a later prompt and keep more than was asked
            // for; a fork must end exactly where it was asked to.
            if verb == Verb::Fork || prompt.is_none() {
                return Err(HistoryError::Refused(NO_BOUNDARY.to_owned()));
            }
        }
        Ok(None)
    }

    /// Removes the session's messages from `boundary` on. The files are T3's
    /// checkpoints' to restore, so OpenCode leaves them alone.
    async fn roll_back_to(&self, native: &str, boundary: &str) -> Result<(), Failure> {
        let session = format!("/api/session/{}/revert", encoded(native));
        // Until it is committed, the next prompt would commit it.
        self.lock().staged.insert(native.to_owned());
        let body = json!({ "messageID": boundary, "files": false });
        let cut = async {
            let stage = format!("{session}/stage");
            self.bounded(Method::POST, &stage, Some(body)).await?;
            let commit = format!("{session}/commit");
            self.bounded(Method::POST, &commit, None).await
        };
        match cut.await {
            Ok(_) => {
                self.lock().staged.remove(native);
                Ok(())
            }
            Err(error) => {
                if let Err(left) = self.clear_revert(native).await {
                    tracing::warn!(error = %left, "could not clear a staged OpenCode revert");
                }
                Err(error)
            }
        }
    }

    /// OpenCode runs an execution to clear a revert, even when none is staged:
    /// it is waited for, so that its end settles no turn.
    pub(super) async fn clear_revert(&self, native: &str) -> Result<(), Failure> {
        let (settles, settled) = oneshot::channel();
        self.lock()
            .clearing
            .insert(native.to_owned(), Some(settles));
        let clear = async {
            let path = format!("/api/session/{}/revert", encoded(native));
            self.call(Method::DELETE, &path, None).await?;
            settled.await.map_err(|_| Failure::Unreachable)
        };
        let cleared = timeout(&*self.instance.host.env.clock, CONFIRM, clear).await;
        let cleared = cleared.unwrap_or(Err(Failure::Slow));
        let mut state = self.lock();
        state.clearing.remove(native);
        if cleared.is_ok() {
            state.staged.remove(native);
        }
        cleared
    }

    pub(super) async fn roll_back(
        self: &Arc<Self>,
        input: &RollbackThread,
    ) -> Result<ThreadSnapshot, HistoryError> {
        let native = self.native_id(&input.provider_thread)?;
        let gate = self.gate(&native);
        let _one = gate.lock().await;
        self.ensure_quiet(&native, Verb::RollBack).await?;
        if !self.lock().threads.contains_key(&native) {
            self.resume(ResumeThread {
                provider_thread: input.provider_thread.clone(),
                thread_id: None,
                model_selection: None,
                runtime_policy: None,
                imported_native_session: false,
                restart_continuation_run: None,
            })
            .await?;
            self.ensure_quiet(&native, Verb::RollBack).await?;
        }
        let kept = match &input.target {
            RollbackTarget::Turn { turn, .. } => Some(&**turn),
            RollbackTarget::ThreadStart { .. } => None,
        };
        let thread = &input.provider_thread.id;
        let boundary = self
            .boundary_after(&native, &input.turns, thread, kept, Verb::RollBack)
            .await?;
        if let Some(boundary) = &boundary {
            self.roll_back_to(&native, boundary).await?;
        }
        self.rolled_back(&input.provider_thread, &native, boundary.is_some())
            .await
    }

    /// The thread as it is after a rewind: its newest prompt is its head.
    async fn rolled_back(
        &self,
        thread: &ProviderThread,
        native: &str,
        cut: bool,
    ) -> Result<ThreadSnapshot, HistoryError> {
        let path = format!(
            "/api/session/{}/message?type=user&order=desc&limit=1",
            encoded(native)
        );
        let head = match self.bounded(Method::GET, &path, None).await {
            Ok(page) => page["data"][0]["id"].as_str().map(str::to_owned),
            // The cut is made: a failed read must not fail the rewind. With
            // nothing cut it is the only check of the session.
            Err(error) if cut => {
                tracing::warn!(%error, "could not read the new head of an OpenCode session");
                None
            }
            Err(error) => return Err(error.into()),
        };
        Ok(ThreadSnapshot {
            provider_thread: self.with_head(thread, head.as_deref()),
            messages: Vec::new(),
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        })
    }

    fn with_head(&self, thread: &ProviderThread, head: Option<&str>) -> ProviderThread {
        let head =
            head.map(|id| json!({"driver": self.driver(), "nativeId": id, "strength": "weak"}));
        let patch = json!({
            "providerSessionId": self.session_id,
            "nativeConversationHeadRef": head,
            "status": "idle",
            "updatedAt": self.instance.host.env.now(),
        });
        patched(self.driver(), thread, patch).unwrap_or_else(|| thread.clone())
    }

    pub(super) async fn read_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, HistoryError> {
        let native = self.native_id(thread)?;
        let path = format!("/api/session/{}/message", encoded(&native));
        let mut query = "order=asc&limit=100".to_owned();
        let mut history = Vec::new();
        loop {
            let mut page = self.api().get(&format!("{path}?{query}")).await?;
            let next = page["cursor"]["next"].as_str().map(str::to_owned);
            let Value::Array(data) = page["data"].take() else {
                return Err(Failure::Unreadable.into());
            };
            let empty = data.is_empty();
            history.extend(data);
            match next {
                Some(next) if !empty => query = format!("limit=100&cursor={}", encoded(&next)),
                _ => break,
            }
        }
        let now = self.instance.host.env.now();
        let app_thread = thread
            .app_thread_id
            .clone()
            .unwrap_or_else(|| self.thread_id.clone());
        let mut messages = Vec::new();
        for message in &history {
            let Some((role, text)) = said(message) else {
                continue;
            };
            let id = message["id"].as_str().unwrap_or_default();
            let created = time(&message["time"]["created"], now);
            let value = json!({
                "createdBy": if role == "user" { "user" } else { "agent" },
                "creationSource": "provider",
                "id": derive::message_from_provider_item(self.driver(), id),
                "threadId": app_thread,
                "runId": null,
                "nodeId": null,
                "role": role,
                "text": text,
                "attachments": [],
                "streaming": false,
                "createdAt": created,
                "updatedAt": created,
            });
            messages.push(record::<Message>(self.driver(), value)?);
        }
        let head = history.iter().rev().find(|it| it["type"] == "user");
        let head = head.and_then(|it| it["id"].as_str());
        Ok(ThreadSnapshot {
            provider_thread: self.with_head(thread, head),
            messages,
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        })
    }

    pub(super) async fn fork(
        self: &Arc<Self>,
        input: &ForkThread,
    ) -> Result<ProviderThread, HistoryError> {
        let source = self.native_id(&input.source)?;
        let gate = self.gate(&source);
        let _one = gate.lock().await;
        self.ensure_quiet(&source, Verb::Fork).await?;
        let selected = match &input.turn {
            None => None,
            Some(id) => {
                let turn = input.source_turns.iter().find(|turn| turn.id == *id);
                Some(turn.ok_or_else(|| {
                    HistoryError::Refused(format!("OpenCode fork boundary turn {id} was not found"))
                })?)
            }
        };
        let before = match selected {
            None => None,
            Some(turn) => {
                let thread = &input.source.id;
                self.boundary_after(&source, &input.source_turns, thread, Some(turn), Verb::Fork)
                    .await?
            }
        };
        let body = match &before {
            Some(before) => json!({ "before": before }),
            None => json!({}),
        };
        let path = format!("/api/session/{}/fork", encoded(&source));
        let forked = self.call(Method::POST, &path, Some(body)).await?;
        let info = &forked["data"];
        let Some(native) = info["id"].as_str() else {
            return Err(Failure::Unreadable.into());
        };
        let now = self.instance.host.env.now();
        let mut forked_from = json!({ "providerThreadId": input.source.id });
        if let Some(turn) = &input.turn {
            forked_from["providerTurnId"] = json!(turn);
        }
        let thread: ProviderThread = record(
            self.driver(),
            json!({
                "id": derive::provider_thread(self.driver(), None, native),
                "driver": self.driver(),
                "providerInstanceId": self.instance.id,
                "providerSessionId": self.session_id,
                "appThreadId": input.target_thread,
                "ownerNodeId": input.owner_node,
                "nativeThreadRef": {"driver": self.driver(), "nativeId": native, "strength": "strong"},
                "nativeConversationHeadRef": null,
                "status": "idle",
                "firstRunOrdinal": null,
                "lastRunOrdinal": null,
                "handoffIds": [],
                "forkedFrom": forked_from,
                "createdAt": now,
                "updatedAt": now,
            }),
        )?;
        // A fork works where its source did until it is moved to its own folder.
        let wanted = input.runtime_policy.as_ref().and_then(|it| it.cwd.clone());
        let there = info["location"]["directory"].as_str();
        let directory = wanted
            .clone()
            .or_else(|| there.map(str::to_owned))
            .unwrap_or_else(|| self.cwd.clone());
        let policy = input
            .runtime_policy
            .clone()
            .unwrap_or_else(|| self.policy.clone());
        let thread = self.register(thread, info, &directory, &policy)?;
        self.write_rules(native, &policy).await?;
        if let Some(cwd) = wanted
            && there.is_some_and(|there| there != cwd)
        {
            let path = format!("/api/session/{}/move", encoded(native));
            let body = json!({ "directory": cwd });
            self.call(Method::POST, &path, Some(body)).await?;
        }
        let loaded = self.lock().threads.get(native).map(|it| it.record.clone());
        Ok(loaded.unwrap_or(thread))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(thread: &str, ordinal: u64, native: &str, dropped: bool) -> ProviderTurn {
        let driver = crate::adapter::driver();
        let mut value = json!({
            "id": format!("turn-{ordinal}"), "providerThreadId": thread, "nodeId": "node",
            "runAttemptId": null,
            "nativeTurnRef": {"driver": driver, "nativeId": native, "strength": "weak"},
            "ordinal": ordinal, "status": "completed", "startedAt": null, "completedAt": null,
        });
        if dropped {
            value["promptDropped"] = true.into();
        }
        record(&driver, value).unwrap()
    }

    #[test]
    fn only_what_the_history_holds_marks_where_it_is_cut() {
        let turns = [
            turn("t", 5, "msg_5", false),
            turn("t", 1, "msg_1", false),
            turn("t", 2, "msg_2", true),
            turn("t", 3, "ses:wake:3", false),
            turn("other", 4, "msg_4", false),
        ];
        let thread = ProviderThreadId::try_from("t".to_owned()).unwrap();
        let after = |kept: Option<&ProviderTurn>| -> Vec<u64> {
            let turns = turns_after(&turns, &thread, kept);
            turns.iter().map(|turn| turn.ordinal).collect()
        };
        assert_eq!(after(None), [1, 5]);
        assert_eq!(after(Some(&turns[1])), [5]);
        assert_eq!(after(Some(&turns[0])), [0u64; 0]);
    }
}
