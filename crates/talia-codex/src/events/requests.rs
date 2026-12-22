//! The cards of what Codex asks a person.

use serde_json::{Value, json};
use talia_model::*;
use talia_provider::AdapterEvent;

use super::{Events, Phase, Step, record, records};
use crate::adapter::{DRIVER, driver, protocol};
use crate::approvals::question_id;
use talia_prims::js;
use talia_provider::AdapterError;

/// What an approval is about.
pub(crate) struct Approval<'a> {
    pub item: &'a str,
    pub request: &'a str,
    pub kind: &'static str,
    pub prompt: Option<String>,
    pub reason: Option<&'a str>,
    /// Fields that only some cards have, or `null`.
    pub more: Value,
}

type Card = Result<(RuntimeRequestId, Step), AdapterError>;

fn broken(error: impl std::fmt::Display) -> AdapterError {
    protocol(format!("Failed to build a request: {error}"))
}

/// `nonEmptyText`.
fn text_or(value: &Value, fallback: &str) -> String {
    match value.as_str().map(js::trim) {
        Some(text) if !text.is_empty() => text.to_owned(),
        _ => fallback.to_owned(),
    }
}

/// The options and texts of the app for a question of Codex.
fn question(question: &Value, index: usize) -> Value {
    let options = question["options"].as_array().into_iter().flatten();
    let options = options.enumerate().map(|(index, option)| {
        let label = option["label"].as_str().unwrap_or_default();
        json!({
            "label": text_or(&option["label"], &format!("Option {}", index + 1)),
            "description": text_or(&option["description"], label),
        })
    });
    json!({
        "id": question_id(question, index),
        "header": text_or(&question["header"], "Question"),
        "question": text_or(&question["question"], "Choose an answer."),
        "options": options.collect::<Vec<_>>(),
    })
}

impl Events {
    pub fn is_active(&self, turn: &str) -> bool {
        { self.turns.get(turn) }.is_some_and(|turn| turn.phase == Phase::Active)
    }

    /// The turn that runs on a native thread.
    pub fn active_turn_of(&self, thread: &str) -> Option<String> {
        let mut turns = self.turns.values();
        turns
            .find(|turn| turn.phase == Phase::Active && turn.native_thread == thread)
            .map(|turn| turn.native.clone())
    }

    pub fn runtime_mode(&self, turn: &str) -> Option<RuntimeMode> {
        let turn = self.turns.get(turn)?;
        Some(turn.input.runtime_policy.runtime_mode)
    }

    /// The app thread the turn was started for.
    pub fn thread_of(&self, turn: &str) -> Option<ThreadId> {
        let turn = self.turns.get(turn)?;
        Some(turn.input.thread_id.clone())
    }

    pub fn project_of(&self, turn: &str) -> Option<ProjectId> {
        let turn = self.turns.get(turn)?;
        Some(turn.input.app_thread.project_id.clone())
    }

    /// Full access, and nothing that narrows it.
    pub fn has_full_access(&self, turn: &str) -> bool {
        self.turns.get(turn).is_some_and(|turn| {
            let policy = &turn.input.runtime_policy;
            policy.runtime_mode == RuntimeMode::FullAccess
                && policy.approval_policy.is_none()
                && policy.sandbox_policy.is_none()
        })
    }

    /// What a file change does to each path.
    pub fn changes_of(&self, turn: &str, item: &str) -> Value {
        let turn = self.turns.get(turn);
        turn.and_then(|turn| turn.change_kinds.get(item).cloned())
            .unwrap_or_default()
    }

    /// `buildApprovalRequestArtifacts`.
    pub fn ask_approval(&mut self, turn: &str, ask: Approval<'_>, now: Timestamp) -> Card {
        let key = format!("{}:approval:{}", ask.item, ask.request);
        let mut fields = json!({ "type": "approval_request", "requestKind": ask.kind });
        if let Some(prompt) = ask.prompt {
            fields["prompt"] = json!(prompt);
        }
        if let Some(reason) = ask.reason.map(js::trim).filter(|it| !it.is_empty()) {
            fields["reason"] = json!(reason);
        }
        if let (Some(fields), Value::Object(more)) = (fields.as_object_mut(), ask.more) {
            fields.extend(more);
        }
        let parent = derive::node_from_provider_item(&driver(), ask.item);
        let kinds = ("approval_request", ask.kind);
        self.card(
            turn,
            (ask.item, ask.request, &key),
            kinds,
            Some(parent),
            fields,
            now,
        )
    }

    /// `buildUserInputRequestArtifacts`.
    pub fn ask_questions(
        &mut self,
        turn: &str,
        item: &str,
        questions: &[Value],
        now: Timestamp,
    ) -> Card {
        let questions = { questions.iter().enumerate() }.map(|(index, it)| question(it, index));
        let questions: Vec<Value> = questions.collect();
        let fields = json!({ "type": "user_input_request", "questions": questions });
        let kinds = ("user_input_request", "user_input");
        self.card(turn, (item, item, item), kinds, None, fields, now)
    }

    /// A message with questions, which Codex does not wait for: the answer goes
    /// to it as a message of its own.
    pub(super) fn ask_in_message(
        &mut self,
        turn: &str,
        item: &Value,
        now: Timestamp,
        step: &mut Step,
    ) {
        let id = item["id"].as_str().unwrap_or_default();
        let asked = item["questions"].as_array().into_iter().flatten();
        let questions = asked.enumerate().map(|(index, asked)| {
            let options = asked["options"].as_array().into_iter().flatten();
            let options = options.map(|label| json!({ "label": label, "description": "" }));
            let options = options.collect::<Vec<_>>();
            let asked = json!({
                "id": index.to_string(),
                "header": "Question",
                "question": asked["title"],
                "options": options,
            });
            question(&asked, index)
        });
        let fields = json!({
            "type": "user_input_request",
            "questions": questions.collect::<Vec<_>>(),
            "responseMode": "message",
        });
        let kinds = ("user_input_request", "user_input");
        let request = format!("async:{id}");
        match self.card(turn, (id, &request, id), kinds, None, fields, now) {
            Ok((_, card)) => step.events.extend(card.events),
            Err(error) => tracing::warn!(%error, "dropped the questions of a message"),
        }
    }

    /// The node, the row and the request of a card. A question's have the ids
    /// of the item that asks; an approval's have ids of their own.
    fn card(
        &mut self,
        turn: &str,
        (item, request, key): (&str, &str, &str),
        (node_kind, kind): (&str, &str),
        approval_of: Option<NodeId>,
        fields: Value,
        now: Timestamp,
    ) -> Card {
        let uuid = self.uuids.v4();
        let by_message = fields["responseMode"] == "message";
        // What a subagent wants to do is asked in the thread the person works
        // in, whose turn may be over.
        let (root, subagent) = match approval_of {
            Some(_) => self.root_of(turn),
            None => (turn.to_owned(), None),
        };
        // Questions in a message can come from a turn whose commands go on.
        let turn = match by_message || subagent.is_some() {
            true => { self.turns.get_mut(&root) }
                .filter(|turn| turn.phase != Phase::Over)
                .or(self.ended.get_mut(&root)),
            false => self.active(&root),
        };
        let turn = turn.ok_or_else(|| protocol("The Codex turn ended"))?;
        let approval_of = subagent.or(approval_of);
        let Some(session) = turn.input.provider_thread.provider_session_id.clone() else {
            return Err(protocol(format!(
                "Provider thread {} is missing a provider session id.",
                turn.provider_thread.id
            )));
        };
        let id =
            talia_prims::ids::runtime_request(DRIVER, Some(turn.id.as_str()), Some(request), &uuid);
        let id: RuntimeRequestId = record(json!(id)).map_err(broken)?;
        let ordinal = turn.position(key, now).ordinal;
        let native_ref = records::native_ref(item);
        let (node_id, item_id, parent) = match approval_of {
            Some(parent) => (
                derive::approval_node(&id),
                json!(derive::approval_turn_item(&id)),
                parent,
            ),
            None => (
                derive::node_from_provider_item(&driver(), item),
                json!(records::item_id(item)),
                turn.parent_node.clone(),
            ),
        };
        let mut step = Step::default();
        step.node(json!({
            "id": node_id,
            "threadId": turn.thread,
            "runId": turn.run,
            "parentNodeId": parent,
            "rootNodeId": turn.root_node,
            "kind": node_kind,
            "status": "waiting",
            "countsForRun": false,
            "providerThreadId": turn.provider_thread.id,
            "providerTurnId": turn.id,
            "nativeItemRef": native_ref,
            "runtimeRequestId": id,
            "checkpointScopeId": null,
            "startedAt": now,
            "completedAt": null,
        }));
        let mut row = json!({
            "id": item_id,
            "threadId": turn.thread,
            "runId": turn.run,
            "nodeId": node_id,
            "providerThreadId": turn.provider_thread.id,
            "providerTurnId": turn.id,
            "nativeItemRef": native_ref,
            "parentItemId": null,
            "ordinal": ordinal,
            "status": "waiting",
            "title": null,
            "startedAt": now,
            "completedAt": null,
            "updatedAt": now,
            "requestId": id,
        });
        if let (Some(row), Value::Object(fields)) = (row.as_object_mut(), fields) {
            row.extend(fields);
        }
        step.item(row);
        let capability = match by_message {
            true => json!({ "type": "message" }),
            false => json!({ "type": "live", "providerSessionId": session }),
        };
        let request = record(json!({
            "id": id,
            "nodeId": node_id,
            "providerTurnId": turn.id,
            "nativeRequestRef": { "driver": DRIVER, "nativeId": request, "strength": "strong" },
            "kind": kind,
            "status": "pending",
            "responseCapability": capability,
            "createdAt": now,
            "resolvedAt": null,
        }))
        .map_err(broken)?;
        step.events.push(AdapterEvent::RuntimeRequestUpdated {
            thread: Some(turn.thread.clone()),
            request: Box::new(request),
        });
        Ok((id, step))
    }
}
