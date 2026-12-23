//! Records as the read tables hold them, for checks that read those tables.
//! `talia-fold` writes the tables; a test puts the rows there itself.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_contracts::stored;
use talia_model::*;
use talia_store::{Query, rusqlite};

use crate::harness::{Harness, event};

pub const AT: &str = "2026-12-21T10:00:00.000Z";

pub fn typed<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

pub fn stored_form<T: Serialize>(value: &T) -> String {
    stored::with(|| talia_json::to_string(value)).unwrap()
}

/// An event of `thread` that carries a whole record.
pub fn about(thread: &str, id: &str, kind: &str, payload: &Value) -> Event {
    event(json!({
        "id": id,
        "threadId": thread,
        "occurredAt": AT,
        "type": kind,
        "payload": payload,
    }))
}

pub fn node(id: &str, thread: &str, status: &str) -> Value {
    json!({
        "id": id, "threadId": thread, "runId": "run:1", "parentNodeId": null,
        "rootNodeId": id, "kind": "root_turn", "status": status, "countsForRun": true,
        "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "runtimeRequestId": null, "checkpointScopeId": null,
        "startedAt": AT, "completedAt": null,
    })
}

pub fn run(id: &str, thread: &str, status: &str, attempt: &str) -> Value {
    json!({
        "id": id, "threadId": thread, "ordinal": 1, "providerInstanceId": "claude",
        "modelSelection": {"instanceId": "claude", "model": "a-model"},
        "providerThreadId": null, "userMessageId": "message:1", "rootNodeId": null,
        "activeAttemptId": attempt, "status": status, "requestedAt": AT,
        "startedAt": null, "completedAt": null, "checkpointId": null,
        "contextHandoffId": null,
    })
}

pub fn provider_thread(id: &str, thread: &str, native_id: &str) -> Value {
    json!({
        "id": id, "driver": "claudeAgent", "providerInstanceId": "claude",
        "providerSessionId": null, "appThreadId": thread, "ownerNodeId": null,
        "nativeThreadRef": {
            "driver": "claudeAgent", "nativeId": native_id, "strength": "strong",
        },
        "nativeConversationHeadRef": null, "status": "idle",
        "firstRunOrdinal": 1, "lastRunOrdinal": 2, "handoffIds": [],
        "forkedFrom": null, "createdAt": AT, "updatedAt": AT,
    })
}

pub fn subagent(id: &str, thread: &str, status: &str) -> Value {
    json!({
        "id": id, "threadId": thread, "runId": "run:1", "parentNodeId": "node:1",
        "origin": "provider_native", "createdBy": "agent", "driver": "claudeAgent",
        "providerInstanceId": "claude", "providerThreadId": null, "childThreadId": null,
        "nativeTaskRef": null, "prompt": "look", "title": null, "model": null,
        "status": status, "result": null, "startedAt": null, "completedAt": null,
        "updatedAt": AT,
    })
}

pub fn runtime_request(id: &str, node_id: &str, status: &str, capability: Value) -> Value {
    json!({
        "id": id, "nodeId": node_id, "providerTurnId": null, "nativeRequestRef": null,
        "kind": "user_input", "status": status, "responseCapability": capability,
        "createdAt": AT, "resolvedAt": null,
    })
}

pub fn user_input_item(id: &str, thread: &str, request: &str, status: &str) -> Value {
    json!({
        "id": id, "threadId": thread, "runId": "run:1", "nodeId": null,
        "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "parentItemId": null, "ordinal": 100, "status": status, "title": null,
        "startedAt": null, "completedAt": null, "updatedAt": AT,
        "type": "user_input_request", "requestId": request, "questions": [],
    })
}

impl Harness {
    /// Runs one statement with `values` bound as text.
    pub async fn seed(&self, sql: &'static str, values: &[&str]) {
        let values: Vec<String> = values.iter().map(|&value| value.to_owned()).collect();
        self.store
            .write(move |tx| tx.run(sql, rusqlite::params_from_iter(values)).map(drop))
            .await
            .unwrap();
    }

    pub async fn seed_node(&self, value: &Value) {
        let node: Node = typed(value);
        self.seed(
            "INSERT OR REPLACE INTO orchestration_v2_projection_nodes (node_id, thread_id, \
             root_node_id, kind, status, payload_json) VALUES (?1, ?2, ?1, 'root_turn', '', ?3)",
            &[
                node.id.as_str(),
                node.thread_id.as_str(),
                &stored_form(&node),
            ],
        )
        .await;
    }

    pub async fn seed_run(&self, value: &Value) {
        let run: Run = typed(value);
        self.seed(
            "INSERT OR REPLACE INTO orchestration_v2_projection_runs (run_id, thread_id, \
             ordinal, provider, status, requested_at, payload_json) \
             VALUES (?1, ?2, ?3, 'claudeAgent', ?4, '', ?5)",
            &[
                run.id.as_str(),
                run.thread_id.as_str(),
                &run.ordinal.to_string(),
                run.status.as_str(),
                &stored_form(&run),
            ],
        )
        .await;
    }

    pub async fn seed_provider_thread(&self, value: &Value) {
        let thread: ProviderThread = typed(value);
        self.seed(
            "INSERT OR REPLACE INTO orchestration_v2_projection_provider_threads \
             (provider_thread_id, thread_id, provider, driver, provider_instance_id, status, \
             last_run_ordinal, updated_at, payload_json) \
             VALUES (?1, ?2, 'claudeAgent', 'claudeAgent', 'claude', 'idle', 2, '', ?3)",
            &[
                thread.id.as_str(),
                thread.app_thread_id.as_ref().unwrap().as_str(),
                &stored_form(&thread),
            ],
        )
        .await;
    }

    pub async fn seed_provider_turn(&self, thread: &str, value: &Value) {
        let turn: ProviderTurn = typed(value);
        self.seed(
            "INSERT OR REPLACE INTO orchestration_v2_projection_provider_turns \
             (provider_turn_id, thread_id, provider_thread_id, node_id, run_attempt_id, ordinal, \
             status, started_at, completed_at, payload_json) \
             VALUES (?1, ?2, ?3, 'node:1', 'attempt:1', CAST(?4 AS INTEGER), 'running', NULL, \
             NULL, ?5)",
            &[
                turn.id.as_str(),
                thread,
                turn.provider_thread_id.as_str(),
                &u64::from(turn.ordinal.clone()).to_string(),
                &stored_form(&turn),
            ],
        )
        .await;
    }

    pub async fn seed_subagent(&self, value: &Value) {
        let subagent: Subagent = typed(value);
        self.seed(
            "INSERT OR REPLACE INTO orchestration_v2_projection_subagents (subagent_id, \
             thread_id, parent_node_id, provider, origin, status, updated_at, payload_json) \
             VALUES (?1, ?2, 'node:1', 'claudeAgent', 'provider_native', '', '', ?3)",
            &[
                subagent.id.as_str(),
                subagent.thread_id.as_str(),
                &stored_form(&subagent),
            ],
        )
        .await;
    }

    pub async fn seed_turn_item(&self, id: &str, thread: &str, value: &Value) {
        let item: TurnItem = typed(value);
        self.seed(
            "INSERT OR REPLACE INTO orchestration_v2_projection_turn_items (turn_item_id, \
             thread_id, ordinal, type, status, updated_at, payload_json) \
             VALUES (?1, ?2, 100, '', '', '', ?3)",
            &[id, thread, &stored_form(&item)],
        )
        .await;
    }

    pub async fn seed_runtime_request(&self, thread: &str, value: &Value) {
        let request: RuntimeRequest = typed(value);
        self.seed(
            "INSERT OR REPLACE INTO orchestration_v2_projection_runtime_requests \
             (runtime_request_id, thread_id, node_id, kind, status, created_at, payload_json) \
             VALUES (?1, ?2, ?3, '', '', '', ?4)",
            &[
                request.id.as_str(),
                thread,
                request.node_id.as_str(),
                &stored_form(&request),
            ],
        )
        .await;
    }
}

pub fn thread(id: &str) -> Value {
    json!({
        "id": id, "projectId": "project:1", "title": "a title",
        "providerInstanceId": "claude",
        "modelSelection": {"instanceId": "claude", "model": "a-model"},
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
        "worktreePath": null, "createdBy": "user", "creationSource": "web",
        "activeProviderThreadId": null,
        "lineage": {"parentThreadId": null, "relationshipToParent": null, "rootThreadId": id},
        "forkedFrom": null, "createdAt": AT, "updatedAt": AT, "archivedAt": null,
        "deletedAt": null,
    })
}

pub fn merge_back() -> Value {
    json!({
        "id": "transfer:2", "type": "merge_back", "sourceThreadId": "thread:a",
        "targetThreadId": "thread:b",
        "sourcePoint": {"threadId": "thread:a", "runId": "run:1"},
        "basePoint": null, "sourceProviderInstanceId": null,
        "targetProviderInstanceId": null, "targetRunId": null, "status": "pending",
        "resolution": null, "createdBy": "user", "error": null, "createdAt": AT,
        "updatedAt": AT, "consumedAt": null,
    })
}

impl Harness {
    pub async fn seed_thread(&self, value: &Value) {
        let thread: Thread = typed(value);
        self.seed(
            "INSERT OR REPLACE INTO orchestration_v2_projection_threads (thread_id, project_id, \
             title, default_provider, runtime_mode, interaction_mode, created_at, updated_at, \
             payload_json) VALUES (?1, 'project:1', '', 'claude', '', '', '', '', ?2)",
            &[thread.id.as_str(), &stored_form(&thread)],
        )
        .await;
    }
}
