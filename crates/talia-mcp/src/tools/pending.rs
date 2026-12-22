//! `t3_pending_request` (`mcp/toolkits/thread/handlers.ts`): the questions a
//! thread waits on, and the answer to one. It never answers a permission.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_kernel::RecordFilter;
use talia_model::{RecordField, RuntimeRequest, Thread, TurnItem};

use super::access::{Calling, Services, failed, id_argument};
use super::output;
use super::routed::{Check, add_routed};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

const NAME: &str = "t3_pending_request";

struct PendingRequest(Arc<Services>);

/// A question that can still be answered.
struct Question {
    thread: Thread,
    /// `questions` of the card, as the thread holds them.
    questions: Value,
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::orchestrator("invalid_request", message.into())
}

/// `required`: a field the chosen action needs.
fn needed(name: &str) -> ToolError {
    invalid(format!("This action needs `{name}`."))
}

fn wire<T: serde::Serialize>(value: &T) -> String {
    let written = serde_json::to_value(value).ok();
    let text = written.as_ref().and_then(Value::as_str);
    text.unwrap_or_default().to_owned()
}

fn is_user_input(request: &RuntimeRequest) -> bool {
    wire(&request.kind) == "user_input"
}

/// `unwrapQuotedQuestionId`: some harnesses wrap a key like `0` in quotes.
fn unwrapped(key: &str, ids: &[&str]) -> Option<String> {
    let stripped = key.strip_prefix('"')?.strip_suffix('"')?;
    let read = serde_json::from_str::<String>(key).ok();
    read.filter(|id| ids.contains(&id.as_str()))
        .or_else(|| ids.contains(&stripped).then(|| stripped.to_owned()))
}

/// `normalizeAnswerKeys`: a quoted key stands for its question when nothing
/// else answers that one.
fn normalized(answers: &Map<String, Value>, ids: &[&str]) -> Map<String, Value> {
    let mut renamed = HashMap::new();
    let mut targets = HashMap::<String, usize>::new();
    for key in answers.keys().filter(|key| !ids.contains(&key.as_str())) {
        let Some(id) = unwrapped(key, ids) else {
            continue;
        };
        if !answers.contains_key(&id) {
            *targets.entry(id.clone()).or_default() += 1;
            renamed.insert(key.as_str(), id);
        }
    }
    let as_answered = |(key, value): (&String, &Value)| {
        let one = renamed.get(key.as_str());
        let id = one.filter(|id| targets.get(*id) == Some(&1));
        (id.unwrap_or(key).clone(), value.clone())
    };
    answers.iter().map(as_answered).collect()
}

impl Services {
    /// `readQuestion`.
    async fn question(
        &self,
        caller: &Arc<Caller>,
        thread_id: Option<&str>,
        request_id: &str,
    ) -> Result<Question, ToolError> {
        let (_, thread) = self.thread(caller, thread_id).await?;
        let filter = RecordFilter {
            turn_item_types: Some(vec!["user_input_request"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::RuntimeRequests, RecordField::TurnItems];
        let records = self.reads()?.thread_records(&thread.id, &fields, filter);
        let records = records.await.map_err(failed)?;
        let requests = &records.runtime_requests;
        let request = requests
            .iter()
            .find(|it| it.id.as_str() == request_id && is_user_input(it));
        let questions = records.turn_items.iter().find_map(|item| match item {
            TurnItem::UserInputRequest(card) if card.request_id.as_str() == request_id => {
                Some(serde_json::to_value(&card.questions))
            }
            _ => None,
        });
        let (Some(request), Some(questions)) = (request, questions) else {
            return Err(invalid("The pending user-input request was not found."));
        };
        match wire(&request.status).as_str() {
            "pending" => Ok(Question {
                thread,
                questions: questions.map_err(failed)?,
            }),
            "resolved" => Err(invalid("The user-input request was already answered.")),
            status => Err(invalid(format!(
                "The user-input request is no longer pending ({status})."
            ))),
        }
    }

    async fn pending_requests(
        &self,
        caller: &Arc<Caller>,
        thread_id: Option<&str>,
    ) -> Result<Value, ToolError> {
        let (_, thread) = self.thread(caller, thread_id).await?;
        let fields = [RecordField::RuntimeRequests];
        let filter = RecordFilter::default();
        let records = self.reads()?.thread_records(&thread.id, &fields, filter);
        let records = records.await.map_err(failed)?;
        let requests = records.runtime_requests.iter();
        let ids: Vec<&str> = requests
            .filter(|it| is_user_input(it) && wire(&it.status) == "pending")
            .map(|it| it.id.as_str())
            .collect();
        Ok(json!({"requestIds": ids}))
    }

    async fn respond(
        &self,
        calling: &Calling,
        thread_id: Option<&str>,
        arguments: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let request_id = id_argument(arguments, "requestId").ok_or_else(|| needed("requestId"))?;
        let answers = arguments.get("answers").and_then(Value::as_object);
        let answers = answers.ok_or_else(|| needed("answers"))?;
        let question = self
            .question(&calling.caller, thread_id, request_id)
            .await?;
        let ids: Vec<&str> = question
            .questions
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|it| it.get("id").and_then(Value::as_str))
            .collect();
        let command = json!({
            "type": "runtime-request.respond",
            "threadId": question.thread.id,
            "commandId": self.new_command_id(),
            "requestId": request_id,
            "answers": normalized(answers, &ids),
            "createdBy": "agent",
            "creationSource": "mcp",
        });
        let dispatched = self.dispatch(calling, command).await?;
        Ok(json!({"sequence": dispatched.sequence}))
    }
}

#[async_trait]
impl Tool for PendingRequest {
    fn is_available(&self) -> bool {
        self.0.reads.get().is_some() && self.0.dispatcher.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.0;
        let arguments = &call.arguments;
        let named = id_argument(arguments, "threadId");
        let request_id = id_argument(arguments, "requestId");
        let result = match arguments.get("action").and_then(Value::as_str) {
            Some("respond") => {
                let calling = services.writing_caller(&call.caller, named).await?;
                services.respond(&calling, named, arguments).await?
            }
            Some("list") => services.pending_requests(&call.caller, named).await?,
            _ => {
                let id = request_id.ok_or_else(|| needed("requestId"))?;
                let question = services.question(&call.caller, named, id).await?;
                json!({"requestId": id, "questions": question.questions})
            }
        };
        Ok(output(NAME, &result))
    }
}

pub(super) fn register(app: &mut talia_app::Registry, services: &Arc<Services>) {
    let responds = |it: &Map<String, Value>| it.get("action") == Some(&json!("respond"));
    let tool = PendingRequest(Arc::clone(services));
    add_routed(app, services, NAME, Check::WritesIf(responds), tool);
}
