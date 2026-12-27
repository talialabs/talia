//! The questions OpenCode asks the user: permissions, and its question tool.

use serde_json::{Value, json};
use talia_contracts::OrchestrationV2RuntimeRequestStatus as RuntimeRequestStatus;
use talia_model::*;
use talia_provider::AdapterEvent;

use super::{Out, State, Turn, record};
use crate::permissions::request_kind;

/// What was asked.
#[derive(Debug, Clone)]
pub(crate) enum Asked {
    Permission(Value),
    Question(Value),
}

impl Asked {
    pub fn payload(&self) -> &Value {
        match self {
            Self::Permission(value) | Self::Question(value) => value,
        }
    }
}

/// A question that waits for its answer.
#[derive(Debug, Clone)]
pub(crate) struct Pending {
    pub id: RuntimeRequestId,
    /// OpenCode's session that asked, which may be a subagent's.
    pub session: String,
    /// OpenCode's session of the thread whose turn shows it.
    pub owner: String,
    pub turn: ProviderTurnId,
    /// The node of the subagent that asked, when one did.
    below: Option<NodeId>,
    node: NodeId,
    item: TurnItemId,
    kind: &'static str,
    created: Timestamp,
    pub asked: Asked,
    record: RuntimeRequest,
}

/// `openCodeQuestionId`
pub(crate) fn question_id(index: usize, question: &Value) -> String {
    let header = question["header"].as_str().unwrap_or_default();
    let header = talia_prims::js::to_lower_case(talia_prims::js::trim(header));
    let mut name = String::new();
    let mut broken = false;
    for c in header.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
            name.push(c);
            broken = false;
        } else if !broken {
            name.push('-');
            broken = true;
        }
    }
    if name.is_empty() {
        format!("question-{index}")
    } else {
        format!("question-{index}-{name}")
    }
}

/// `toOpenCodeQuestionAnswers`
pub(crate) fn question_answers(request: &Value, answers: &Value) -> Value {
    let questions = request["questions"].as_array();
    let answered = questions
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, question)| {
            let by = |key: Option<&str>| key.and_then(|key| answers.get(key));
            let raw = answers
                .get(question_id(index, question))
                .filter(|value| !value.is_null())
                .or_else(|| by(question["header"].as_str()).filter(|value| !value.is_null()))
                .or_else(|| by(question["question"].as_str()));
            match raw {
                Some(Value::Array(values)) => values
                    .iter()
                    .filter(|value| value.is_string())
                    .cloned()
                    .collect(),
                Some(Value::String(text)) if !talia_prims::js::trim(text).is_empty() => {
                    vec![json!(text)]
                }
                _ => Vec::new(),
            }
        })
        .map(Value::Array)
        .collect();
    Value::Array(answered)
}

fn questions(request: &Value) -> Value {
    let text = |value: &Value| {
        value
            .as_str()
            .map(talia_prims::js::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let questions = request["questions"].as_array();
    let shown = questions
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, question)| {
            let header = text(&question["header"]);
            let asked = text(&question["question"]).or_else(|| header.clone());
            let fallback = format!("Question {}", index + 1);
            let options = question["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|option| {
                    let label = text(&option["label"]);
                    let description = text(&option["description"]).or_else(|| label.clone());
                    json!({
                        "label": label.unwrap_or_else(|| "Option".to_owned()),
                        "description": description.unwrap_or_else(|| "Option".to_owned()),
                    })
                })
                .collect::<Vec<_>>();
            let mut shown = json!({
                "id": question_id(index, question),
                "header": header.unwrap_or_else(|| fallback.clone()),
                "question": asked.unwrap_or(fallback),
                "options": options,
            });
            if let Some(multiple) = question.get("multiple") {
                shown["multiSelect"] = multiple.clone();
            }
            if let Some(custom) = question.get("custom") {
                shown["allowCustomAnswer"] = custom.clone();
            }
            shown
        })
        .collect();
    Value::Array(shown)
}

/// The node and the item of a request.
fn show(
    pending: &Pending,
    turn: &mut Turn,
    out: &mut Out,
    node_status: &str,
    item_status: &str,
    completed: Option<Timestamp>,
) {
    let native = pending.asked.payload()["id"].as_str().unwrap_or_default();
    let question = matches!(pending.asked, Asked::Question(_));
    let now = out.now;
    out.node(json!({
        "id": pending.node,
        "threadId": turn.thread,
        "runId": turn.run,
        "parentNodeId": pending.below.as_ref().unwrap_or(&turn.root_node),
        "rootNodeId": turn.root_node,
        "kind": if question { "user_input_request" } else { "approval_request" },
        "status": node_status,
        "countsForRun": false,
        "providerThreadId": turn.provider_thread,
        "providerTurnId": turn.id,
        "nativeItemRef": out.native_ref(native, "strong"),
        "runtimeRequestId": pending.id,
        "checkpointScopeId": null,
        "startedAt": pending.created,
        "completedAt": completed,
    }));
    let mut item = json!({
        "id": pending.item,
        "threadId": turn.thread,
        "runId": turn.run,
        "nodeId": pending.node,
        "providerThreadId": turn.provider_thread,
        "providerTurnId": turn.id,
        "nativeItemRef": out.native_ref(native, "strong"),
        "parentItemId": null,
        "ordinal": turn.ordinal(native),
        "status": item_status,
        "startedAt": pending.created,
        "completedAt": completed,
        "updatedAt": now,
        "requestId": pending.id,
    });
    match &pending.asked {
        Asked::Question(request) => {
            item["title"] = json!("User input");
            item["type"] = json!("user_input_request");
            item["questions"] = questions(request);
        }
        Asked::Permission(request) => {
            let permission = request["permission"].as_str().unwrap_or_default();
            let patterns = request["patterns"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>();
            item["title"] = json!(talia_agent_names::stored_label(permission));
            item["type"] = json!("approval_request");
            item["requestKind"] = json!(if pending.kind == "user_input" {
                "command"
            } else {
                pending.kind
            });
            item["prompt"] = if patterns.is_empty() {
                json!(permission)
            } else {
                json!(patterns.join("\n"))
            };
        }
    }
    out.item(item);
}

impl State {
    /// `emitRuntimeRequest`: shows a question in the running turn of the
    /// thread of `owner`. False when it has none.
    pub(super) fn show_request(
        &mut self,
        owner: &str,
        asked: Asked,
        uuid: &str,
        session_id: &ProviderSessionId,
        out: &mut Out,
    ) -> bool {
        let payload = asked.payload();
        let native = payload["id"].as_str().unwrap_or_default().to_owned();
        if self.requests.contains_key(&native) || self.answered.contains(&native) {
            return true;
        }
        let session = payload["sessionID"].as_str().unwrap_or_default().to_owned();
        let kind = match &asked {
            Asked::Question(_) => "user_input",
            Asked::Permission(request) => {
                let tool = request["tool"]["callID"].as_str().and_then(|call| {
                    let turn = self.threads.get(&session)?.turn.as_ref()?;
                    turn.tool_names.get(call).map(String::as_str)
                });
                request_kind(request["permission"].as_str().unwrap_or_default(), tool)
            }
        };
        // What a subagent asks is asked in the thread it works for.
        let (owner, below) = self.top_of(owner);
        let owner = owner.as_str();
        let Some(thread) = self.threads.get_mut(owner) else {
            return false;
        };
        let Some(turn) = thread.turn.as_mut() else {
            return false;
        };
        let id = talia_prims::ids::runtime_request(
            out.driver().as_str(),
            Some(turn.id.as_str()),
            Some(&native),
            uuid,
        );
        let now = out.now;
        let record_of = json!({
            "id": id,
            "nodeId": derive::approval_node(&id_of(&id)),
            "providerTurnId": turn.id,
            "nativeRequestRef": out.native_ref(&native, "strong"),
            "kind": kind,
            "status": "pending",
            "responseCapability": {"type": "live", "providerSessionId": session_id},
            "createdAt": now,
            "resolvedAt": null,
        });
        let request: RuntimeRequest = match record(out.driver(), record_of) {
            Ok(request) => request,
            Err(error) => {
                tracing::error!(%error, "dropped a question of OpenCode");
                return true;
            }
        };
        let pending = Pending {
            id: request.id.clone(),
            session,
            owner: owner.to_owned(),
            turn: turn.id.clone(),
            below,
            node: derive::approval_node(&request.id),
            item: derive::approval_turn_item(&request.id),
            kind,
            created: now,
            asked,
            record: request.clone(),
        };
        show(&pending, turn, out, "waiting", "waiting", None);
        thread.requests.insert(pending.id.clone(), request.clone());
        let thread_id = turn.thread.clone();
        self.requests.insert(native, pending);
        // An answer can come as soon as the question is out.
        out.push(AdapterEvent::RuntimeRequestUpdated {
            thread: Some(thread_id),
            request: Box::new(request),
        });
        self.session_status("waiting", Some(Value::Null), out);
        true
    }

    /// `resolveRuntimeRequest`: the question of OpenCode's id `native` is over.
    /// `held` is its turn when that is being ended.
    pub(super) fn resolve_request(
        &mut self,
        native: &str,
        status: &str,
        out: &mut Out,
        held: Option<&mut Turn>,
    ) {
        let Some(pending) = self.requests.shift_remove(native) else {
            return;
        };
        let now = out.now;
        let mut resolved = pending.record.clone();
        resolved.status = match status {
            "resolved" => RuntimeRequestStatus::Resolved,
            _ => RuntimeRequestStatus::Cancelled,
        };
        resolved.resolved_at = Some(now);
        // The turn being ended is out of its thread; another one's row is in
        // that of its thread.
        let held = held.filter(|turn| turn.id == pending.turn);
        let thread = self.threads.get_mut(&pending.owner);
        let turn = match (held, thread) {
            (Some(turn), thread) => {
                if let Some(thread) = thread {
                    thread.requests.insert(pending.id.clone(), resolved.clone());
                }
                Some(turn)
            }
            (None, Some(thread)) => {
                thread.requests.insert(pending.id.clone(), resolved.clone());
                thread.turn.as_mut()
            }
            (None, None) => None,
        };
        let Some(turn) = turn else {
            return;
        };
        out.push(AdapterEvent::RuntimeRequestUpdated {
            thread: Some(turn.thread.clone()),
            request: Box::new(resolved),
        });
        let (node, item) = match status {
            "resolved" => ("completed", "completed"),
            _ => ("cancelled", "cancelled"),
        };
        show(&pending, turn, out, node, item, Some(now));
        if self.requests.is_empty() {
            self.session_status("running", None, out);
        }
    }
}

fn id_of(id: &str) -> RuntimeRequestId {
    RuntimeRequestId::try_from(id.to_owned()).expect("a derived id is not blank")
}
