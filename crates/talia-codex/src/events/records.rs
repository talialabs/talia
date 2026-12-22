//! The records upstream's event handlers write, as the objects they write.

use serde_json::{Map, Value, json};
use talia_model::*;

use super::turn::{Position, Turn};
use crate::adapter::{DRIVER, driver};

pub(super) fn native_ref(native: &str) -> Value {
    json!({ "driver": DRIVER, "nativeId": native, "strength": "strong" })
}

pub(super) fn item_id(native: &str) -> TurnItemId {
    derive::turn_item_from_provider_item(&driver(), native)
}

pub(super) fn node_id(native: &str) -> NodeId {
    derive::node_from_provider_item(&driver(), native)
}

pub(super) fn message_id(native: &str) -> MessageId {
    derive::message_from_provider_item(&driver(), native)
}

/// Where an item is in its life. `ended` is set with the final status.
#[derive(Clone, Copy)]
pub(super) struct Stage {
    pub status: &'static str,
    pub ended: Option<Timestamp>,
    pub updated: Timestamp,
}

impl Stage {
    pub fn running(now: Timestamp) -> Self {
        Self {
            status: "running",
            ended: None,
            updated: now,
        }
    }

    pub fn ended(status: &'static str, now: Timestamp) -> Self {
        Self {
            status,
            ended: Some(now),
            updated: now,
        }
    }
}

/// `codexItemStatus`.
pub(super) fn stage_of(status: Option<&str>, now: Timestamp) -> Stage {
    match status {
        Some("completed") => Stage::ended("completed", now),
        Some("failed") => Stage::ended("failed", now),
        Some("declined") => Stage::ended("cancelled", now),
        _ => Stage::running(now),
    }
}

pub(super) fn node(turn: &Turn, native: &str, kind: &str, at: Position, stage: Stage) -> Value {
    json!({
        "id": node_id(native),
        "threadId": turn.thread,
        "runId": turn.run,
        "parentNodeId": turn.parent_node,
        "rootNodeId": turn.root_node,
        "kind": kind,
        "status": stage.status,
        "countsForRun": false,
        "providerThreadId": turn.provider_thread.id,
        "providerTurnId": turn.id,
        "nativeItemRef": native_ref(native),
        "runtimeRequestId": null,
        "checkpointScopeId": null,
        "startedAt": at.started_at,
        "completedAt": stage.ended,
    })
}

/// A turn item of its own node. `fields` holds what its type adds, and may
/// replace the title.
pub(super) fn item(
    turn: &Turn,
    native: &str,
    kind: &str,
    at: Position,
    stage: Stage,
    fields: Value,
) -> Value {
    let mut item = json!({
        "id": item_id(native),
        "threadId": turn.thread,
        "runId": turn.run,
        "nodeId": node_id(native),
        "providerThreadId": turn.provider_thread.id,
        "providerTurnId": turn.id,
        "nativeItemRef": native_ref(native),
        "parentItemId": null,
        "ordinal": at.ordinal,
        "status": stage.status,
        "title": null,
        "startedAt": at.started_at,
        "completedAt": stage.ended,
        "updatedAt": stage.updated,
        "type": kind,
    });
    merge(&mut item, fields);
    item
}

/// `{ ...target, ...fields }`.
pub(super) fn merge(target: &mut Value, fields: Value) {
    if let (Some(target), Value::Object(fields)) = (target.as_object_mut(), fields) {
        target.extend(fields);
    }
}

/// The turn's record, without its end.
pub(super) fn provider_turn(turn: &Turn, status: &str, ended: Option<Timestamp>) -> Value {
    json!({
        "id": turn.id,
        "providerThreadId": turn.provider_thread.id,
        "nodeId": turn.node,
        "runAttemptId": turn.subagent.is_none().then_some(&turn.input.attempt_id),
        "nativeTurnRef": native_ref(&turn.native),
        "ordinal": turn.ordinal,
        "status": status,
        "startedAt": turn.started_at,
        "completedAt": ended,
    })
}

/// An object of the fields that are there.
pub(super) fn present<const N: usize>(fields: [(&str, Option<Value>); N]) -> Map<String, Value> {
    fields
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?)))
        .collect()
}

/// A row of the app itself about this turn.
pub(super) fn notice(
    turn: &mut Turn,
    key: &str,
    title: &str,
    text: &str,
    level: Option<&str>,
    now: Timestamp,
) -> Value {
    let at = turn.position(key, now);
    let mut row = json!({
        "id": item_id(key),
        "threadId": turn.thread,
        "runId": turn.run,
        "nodeId": turn.node,
        "providerThreadId": turn.provider_thread.id,
        "providerTurnId": turn.id,
        "nativeItemRef": { "driver": DRIVER, "nativeId": key, "strength": "weak" },
        "parentItemId": null,
        "ordinal": at.ordinal,
        "type": "system_notice",
        "status": "completed",
        "title": title,
        "message": text,
        "startedAt": at.started_at,
        "completedAt": at.started_at,
        "updatedAt": at.started_at,
    });
    if let Some(level) = level {
        row["level"] = json!(level);
    }
    row
}
