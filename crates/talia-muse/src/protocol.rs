//! What Muse sends, as far as it is read (`protocol.ts`). A record that does
//! not read ends the host, except for one that only informs.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_contracts::ProviderApprovalDecision as Decision;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Child {
    pub child_id: String,
    pub attempt: i64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Answer {
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// One thing of a turn: a message, reasoning, a tool call, a subagent.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    #[serde(default)]
    pub entry_id: Option<String>,
    #[serde(default)]
    pub children: Option<Vec<Child>>,
    #[serde(default)]
    pub final_summary: Option<String>,
    pub item_id: String,
    pub kind: String,
    pub revision: i64,
    pub status: String,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub summary: Option<Vec<String>>,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub args: Option<String>,
    #[serde(default)]
    pub visible_output: Option<String>,
    #[serde(default)]
    pub failure_reason: Option<String>,
    #[serde(default)]
    pub fallback_text: Option<String>,
    #[serde(default)]
    pub command_text: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i64>,
    #[serde(default)]
    pub subagent_id: Option<String>,
    #[serde(default)]
    pub child_session_id: Option<String>,
    #[serde(default)]
    pub objective: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub control_status: Option<String>,
    #[serde(default)]
    pub result: Option<Answer>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

impl Item {
    fn check(&self) -> Result<(), String> {
        if self.item_id.is_empty() || self.kind.is_empty() || self.status.is_empty() {
            return Err("an item without id, kind or status".to_owned());
        }
        if self.revision <= 0 {
            return Err("an item's revision is not positive".to_owned());
        }
        Ok(())
    }
}

pub fn decode<T: DeserializeOwned>(value: &Value) -> Result<T, String> {
    T::deserialize(value).map_err(|error| error.to_string())
}

pub fn item(value: &Value) -> Result<Item, String> {
    let item: Item = decode(value)?;
    item.check()?;
    Ok(item)
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub session_id: String,
    #[serde(default)]
    pub model_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Snapshot {
    pub state: Items,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Items {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct History {
    #[serde(default)]
    pub items: Option<Vec<Item>>,
    #[serde(default)]
    pub none_reason: Option<String>,
    #[serde(default)]
    pub snapshot: Option<Snapshot>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SessionResult {
    pub session: Session,
    #[serde(default)]
    pub history: Option<History>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TurnResult {
    pub turn_id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub choice_id: String,
    pub label: String,
    pub decision: String,
    pub scope: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Subject {
    pub kind: String,
    #[serde(default)]
    pub access: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub approval_id: String,
    pub session_id: String,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    /// Set when a workflow's child asks; `turn_id` is then the child's run.
    #[serde(default)]
    pub subagent_origin: Option<Value>,
    pub current_requirement_id: Value,
    pub available_choices: Vec<Choice>,
    pub subject: Subject,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub mode: String,
    #[serde(default)]
    pub min_selections: Option<i64>,
    #[serde(default)]
    pub max_selections: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Question {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<QuestionOption>,
    pub selection: Selection,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UserInput {
    pub user_input_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub questions: Vec<Question>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub reasoning_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: Option<u64>,
    #[serde(default)]
    pub cache_write_tokens: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageEvent {
    pub turn_id: String,
    pub prompt_tokens: u64,
    pub usage: Usage,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used_tokens: u64,
    #[serde(default)]
    pub window_tokens: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Todo {
    pub text: String,
    pub status: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TodoList {
    pub items: Vec<Todo>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    pub resets_at_ms: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TurnError {
    pub message: String,
    #[serde(default)]
    pub quota: Option<Quota>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TurnCompleted {
    pub turn_id: String,
    pub terminal: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub error: Option<TurnError>,
    #[serde(default)]
    pub usage: Option<Usage>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SourceEvent {
    pub id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SourceRange {
    pub first: SourceEvent,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RetryScheduled {
    pub turn_id: String,
    pub attempt: u64,
    pub next_attempt: u64,
    pub max_attempts: u64,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub error_kind: Option<String>,
    #[serde(default)]
    pub http_status: Option<i64>,
    pub retry_delay_ms: f64,
    pub source_range: SourceRange,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CompactResult {
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
}

/// `museApprovalDecision`: what one of Muse's choices is to a thread.
pub fn approval_decision(decision: &str, scope: &str) -> Option<Decision> {
    match decision {
        "approved" => Some(Decision::Accept),
        "approvedForSession" => Some(Decision::AcceptForSession),
        "approvedPolicyAmendment" => match scope {
            "session" => Some(Decision::AcceptForSession),
            "localPersistent" => Some(Decision::AcceptAlways),
            _ => None,
        },
        "denied" | "deniedPolicyAmendment" => Some(Decision::Decline),
        "abort" => Some(Decision::Cancel),
        _ => None,
    }
}

/// `museApprovalChoices`: the choice behind each decision, the narrowest one. A
/// shell approval offers to abort instead of to deny, so declining falls back
/// to that.
pub fn approval_choices(choices: &[Choice]) -> Vec<(Decision, &Choice)> {
    let rank = |choice: &Choice| {
        let scope = match choice.scope.as_str() {
            "once" => 0,
            "session" => 2,
            _ => 4,
        };
        scope + i32::from(choice.decision.ends_with("PolicyAmendment"))
    };
    let mut found: Vec<(Decision, &Choice)> = Vec::new();
    for choice in choices {
        let Some(decision) = approval_decision(&choice.decision, &choice.scope) else {
            continue;
        };
        match found.iter_mut().find(|(it, _)| *it == decision) {
            Some(previous) if rank(choice) < rank(previous.1) => previous.1 = choice,
            Some(_) => {}
            None => found.push((decision, choice)),
        }
    }
    let abort = found
        .iter()
        .find(|(it, _)| *it == Decision::Cancel)
        .map(|(_, choice)| *choice);
    if let Some(abort) = abort
        && !found.iter().any(|(it, _)| *it == Decision::Decline)
    {
        found.push((Decision::Decline, abort));
    }
    found
}

/// `museApprovalOptions`: what the user is offered.
pub fn approval_options(choices: &[Choice]) -> Vec<(Decision, String)> {
    let found = approval_choices(choices);
    let declining = found
        .iter()
        .find(|(it, _)| *it == Decision::Decline)
        .map(|(_, choice)| choice.choice_id.clone());
    found
        .into_iter()
        .filter(|(decision, choice)| {
            *decision != Decision::Cancel || Some(&choice.choice_id) != declining.as_ref()
        })
        .map(|(decision, choice)| (decision, choice.label.clone()))
        .collect()
}
