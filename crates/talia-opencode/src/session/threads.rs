//! The threads of a session: each one is a session of OpenCode (`ensureThread`,
//! `resumeThread`, `readThreadSnapshot`).

use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{EnsureThread, ResumeThread, RuntimePolicy, ThreadSnapshot};

use super::records::time;
use super::{NativeThread, Shared, State, record};
use crate::client::ClientError;
use crate::permissions;

/// Why a thread could not be opened or read.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ThreadError {
    #[error(transparent)]
    Server(#[from] ClientError),
    #[error(transparent)]
    Record(#[from] talia_provider::AdapterError),
    #[error("OpenCode {0} returned no response payload.")]
    Empty(&'static str),
}

impl State {
    pub(super) fn register(
        &mut self,
        native: &str,
        thread: ProviderThread,
        permission: Option<&Value>,
    ) {
        let permission = permission.and_then(Value::as_array).cloned();
        if let Some(known) = self.threads.get_mut(native) {
            known.record = thread;
            if let Some(permission) = permission {
                known.permission = permission;
            }
            return;
        }
        let state = NativeThread::new(thread, permission.unwrap_or_default(), None);
        self.threads.insert(native.to_owned(), state);
    }
}

impl Shared {
    pub(super) fn disabled_skills(&self, thread: Option<&ThreadId>) -> Vec<String> {
        thread
            .and_then(|thread| self.instance.host.mcp.read(thread))
            .map(|session| session.tools.disabled_skills.clone())
            .unwrap_or_default()
    }

    /// The folder whose files the messages name. A server somebody else runs may
    /// not share it.
    pub(super) fn attachments(&self) -> Option<&std::path::Path> {
        (!self.external).then_some(self.instance.host.attachments_dir.as_path())
    }

    /// Writes the rules of a policy into a thread's session and the sessions
    /// below it, where they are not there yet (`applyPermissionRules`).
    pub(super) async fn apply_permissions(
        &self,
        native: &str,
        policy: &RuntimePolicy,
    ) -> Result<(), ClientError> {
        // A subagent's session has what its thread's rules leave it, which the
        // thread's writes below itself.
        let root = self.lock().top_of(native).0;
        self.apply_own_permissions(&root, policy).await?;
        self.rule_children(&root).await
    }

    async fn apply_own_permissions(
        &self,
        native: &str,
        policy: &RuntimePolicy,
    ) -> Result<(), ClientError> {
        let (app_thread, previous) = {
            let state = self.lock();
            let Some(thread) = state.threads.get(native) else {
                return Ok(());
            };
            (
                thread.record.app_thread_id.clone(),
                thread.permission.clone(),
            )
        };
        let disabled = self.disabled_skills(app_thread.as_ref());
        let permission = permissions::rules(policy, self.attachments(), &disabled);
        if permission == previous {
            return Ok(());
        }
        let body = json!({"permission": permission});
        self.client
            .patch(&format!("/session/{native}"), &body)
            .await?;
        if let Some(thread) = self.lock().threads.get_mut(native) {
            thread.permission = permission;
        }
        Ok(())
    }

    fn provider_thread(
        &self,
        thread: &ThreadId,
        session: &Value,
        native: &str,
    ) -> Result<ProviderThread, ThreadError> {
        let now = self.instance.host.env.now();
        let value = json!({
            "id": derive::provider_thread(self.driver(), None, native),
            "driver": self.driver(),
            "providerInstanceId": self.instance.id,
            "providerSessionId": self.session_id,
            "appThreadId": thread,
            "ownerNodeId": null,
            "nativeThreadRef": {"driver": self.driver(), "nativeId": native, "strength": "strong"},
            "nativeConversationHeadRef": null,
            "status": "idle",
            "firstRunOrdinal": null,
            "lastRunOrdinal": null,
            "handoffIds": [],
            "forkedFrom": null,
            "createdAt": time(&session["time"]["created"], now),
            "updatedAt": time(&session["time"]["updated"], now),
        });
        Ok(record(self.driver(), value)?)
    }

    pub(super) async fn ensure(&self, input: EnsureThread) -> Result<ProviderThread, ThreadError> {
        if let Some(existing) = &input.existing
            && existing.native_thread_ref.is_some()
        {
            return self
                .resume(ResumeThread {
                    provider_thread: existing.clone(),
                    thread_id: Some(input.thread_id.clone()),
                    model_selection: None,
                    runtime_policy: None,
                    imported_native_session: false,
                    restart_continuation_run: None,
                })
                .await;
        }
        let disabled = self.disabled_skills(Some(&input.thread_id));
        let permission = permissions::rules(&input.runtime_policy, self.attachments(), &disabled);
        // OpenCode writes a title only for a session created without one.
        let body = json!({"permission": permission});
        let session = self.client.post("/session", Some(&body)).await?;
        let native = session["id"]
            .as_str()
            .ok_or(ThreadError::Empty("session.create"))?;
        let created = self.provider_thread(&input.thread_id, &session, native)?;
        let thread = match input.existing {
            None => created,
            Some(mut existing) => {
                existing.provider_session_id = created.provider_session_id;
                existing.native_thread_ref = created.native_thread_ref;
                existing.native_conversation_head_ref = created.native_conversation_head_ref;
                existing.status = created.status;
                existing.updated_at = created.updated_at;
                existing
            }
        };
        let permission = Value::Array(permission);
        self.lock()
            .register(native, thread.clone(), Some(&permission));
        Ok(thread)
    }

    pub(super) async fn resume(&self, input: ResumeThread) -> Result<ProviderThread, ThreadError> {
        let native = self.native_id(&input.provider_thread)?;
        let session = self.client.get(&format!("/session/{native}")).await?;
        if !session.is_object() {
            return Err(ThreadError::Empty("session.get"));
        }
        // OpenCode 1.x runs a session where it lives, so one left behind by a
        // move to another worktree has to follow.
        if session["directory"] != self.cwd.as_str() {
            let paths = self.client.get("/path").await?;
            let directory = paths["directory"]
                .as_str()
                .ok_or(ThreadError::Empty("path.get"))?;
            if session["directory"] != directory {
                let body = json!({"sessionID": native, "destination": {"directory": directory}});
                self.client
                    .post("/experimental/control-plane/move-session", Some(&body))
                    .await?;
            }
        }
        let now = self.instance.host.env.now();
        let mut thread = input.provider_thread;
        thread.provider_session_id = Some(self.session_id.clone());
        thread.status = record(self.driver(), json!("idle"))?;
        thread.updated_at = time(&session["time"]["updated"], now);
        self.lock()
            .register(&native, thread.clone(), session.get("permission"));
        if let Some(policy) = &input.runtime_policy {
            self.apply_permissions(&native, policy).await?;
        }
        Ok(thread)
    }

    pub(super) async fn snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, ThreadError> {
        let native = self.native_id(thread)?;
        let session = self.client.get(&format!("/session/{native}")).await?;
        let listed = self
            .client
            .get(&format!("/session/{native}/message"))
            .await?;
        let listed = listed
            .as_array()
            .ok_or(ThreadError::Empty("session.messages"))?;
        // Reverted messages stay in the list: the history ends before them.
        let reverted = session["revert"]["messageID"].as_str();
        let kept = listed
            .iter()
            .take_while(|entry| reverted.is_none() || entry["info"]["id"].as_str() != reverted)
            .cloned()
            .collect::<Vec<_>>();
        let now = self.instance.host.env.now();
        let app_thread = thread
            .app_thread_id
            .clone()
            .unwrap_or_else(|| self.thread_id.clone());
        let mut messages = Vec::new();
        for entry in &kept {
            let info = &entry["info"];
            let text = entry["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|part| {
                    part["type"] == "text" && part["ignored"] != true && part["synthetic"] != true
                })
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if text.is_empty() {
                continue;
            }
            let id = info["id"].as_str().unwrap_or_default();
            let created = time(&info["time"]["created"], now);
            let updated = match info["role"].as_str() {
                Some("assistant") => time(&info["time"]["completed"], created),
                _ => created,
            };
            let value = json!({
                "createdBy": if info["role"] == "user" { "user" } else { "agent" },
                "creationSource": "provider",
                "id": derive::message_from_provider_item(self.driver(), id),
                "threadId": app_thread,
                "runId": null,
                "nodeId": null,
                "role": info["role"],
                "text": text,
                "attachments": [],
                "streaming": false,
                "createdAt": created,
                "updatedAt": updated,
            });
            messages.push(record::<Message>(self.driver(), value)?);
        }
        let last_user = kept
            .iter()
            .rev()
            .find(|entry| entry["info"]["role"] == "user")
            .and_then(|entry| entry["info"]["id"].as_str());
        let mut snapshot = thread.clone();
        snapshot.provider_session_id = Some(self.session_id.clone());
        snapshot.native_conversation_head_ref = match last_user {
            Some(id) => Some(record(
                self.driver(),
                json!({"driver": self.driver(), "nativeId": id, "strength": "weak"}),
            )?),
            None => None,
        };
        snapshot.status = record(self.driver(), json!("idle"))?;
        snapshot.updated_at = now;
        let requests = {
            let state = self.lock();
            let known = state.threads.get(&native);
            known.map(|it| it.requests.values().cloned().collect())
        };
        Ok(ThreadSnapshot {
            provider_thread: snapshot,
            messages,
            reasoning_messages: Vec::new(),
            runtime_requests: requests.unwrap_or_default(),
            provider_payload: Some(Value::Array(kept)),
        })
    }
}
