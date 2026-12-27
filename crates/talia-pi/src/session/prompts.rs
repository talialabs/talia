//! What an extension of Pi asks the user (`handleExtensionUiRequest`): the
//! approvals of Supervised mode come this way, and so does any question.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_contracts::ProviderApprovalDecision;
use talia_model::*;
use talia_provider::{AdapterError, AdapterEvent, RequestResponse};
use tokio::task::AbortHandle;

use super::{Shared, State, record};
use crate::ask::{self, CustomAnswer};
use crate::tool_items::{approval_kind, asked_title};

/// A dialog of Pi's that waits for its answer.
pub(super) struct Pending {
    /// Pi's id of the dialog.
    native: String,
    method: &'static str,
    approval: String,
    /// In milliseconds since 1970; `None`: Pi waits for ever.
    expires: Option<i64>,
    expiry: Option<AbortHandle>,
    custom: Option<CustomAnswer>,
    thread: ThreadId,
    request: Value,
    node: Value,
    item: Value,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(expiry) = &self.expiry {
            expiry.abort();
        }
    }
}

fn text<'a>(event: &'a Value, key: &str) -> Option<&'a str> {
    event.get(key).and_then(Value::as_str)
}

/// `piQuestion`: a `select`, `input` or `editor` as a question of the thread.
fn question(id: &str, method: &str, title: &str, event: &Value) -> Value {
    let options: Vec<Value> = match method {
        "select" => event["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|option| {
                let shown = if option.is_empty() {
                    "Empty value"
                } else {
                    option
                };
                json!({ "label": shown, "description": shown, "value": option })
            })
            .collect(),
        "editor" => Vec::new(),
        _ => vec![json!({
            "label": "Submit empty value",
            "description": "Send an empty string to the extension.",
            "value": "",
        })],
    };
    // A select or editor carries only a title, so it is shown once, as the
    // question. A blank placeholder is no question.
    let detail = [text(event, "message"), text(event, "placeholder")]
        .into_iter()
        .flatten()
        .find(|it| !talia_prims::js::trim(it).is_empty());
    let titled = if talia_prims::js::trim(title).is_empty() {
        "Question"
    } else {
        title
    };
    let mut out = json!({
        "id": id,
        "header": if detail.is_none() { "Question" } else { titled },
        "question": detail.unwrap_or(titled),
        "options": options,
    });
    if method == "editor" {
        out["initialAnswer"] = text(event, "prefill").unwrap_or_default().into();
    }
    out
}

/// What is sent back for a decision or an answer (`piUiResponse`).
fn response(
    method: &str,
    question: &str,
    decision: Option<ProviderApprovalDecision>,
    answers: Option<&Value>,
) -> Map<String, Value> {
    let mut out = Map::new();
    if method == "confirm" {
        match decision {
            Some(ProviderApprovalDecision::Accept | ProviderApprovalDecision::AcceptForSession) => {
                out.insert("confirmed".to_owned(), true.into());
            }
            Some(ProviderApprovalDecision::Decline) => {
                out.insert("confirmed".to_owned(), false.into());
            }
            _ => {
                out.insert("cancelled".to_owned(), true.into());
            }
        }
        return out;
    }
    // Pi tells an empty value from a cancelled dialog.
    match answers
        .and_then(|it| it.get(question))
        .and_then(Value::as_str)
    {
        Some(answer) => out.insert("value".to_owned(), answer.into()),
        None => out.insert("cancelled".to_owned(), true.into()),
    };
    out
}

impl State {
    /// The words typed for the question whose input is now asked for.
    fn follow_up(&mut self, title: &str) -> Option<String> {
        let prefix = self
            .follow_ups
            .keys()
            .filter(|prefix| title.starts_with(prefix.as_str()))
            .max_by_key(|prefix| prefix.len())?
            .clone();
        let queued = self.follow_ups.get_mut(&prefix)?;
        let value = queued.pop_front().unwrap_or_default();
        if queued.is_empty() {
            self.follow_ups.remove(&prefix);
        }
        Some(value)
    }
}

impl Shared {
    fn send_answer(
        &self,
        native: &str,
        mut answer: Map<String, Value>,
    ) -> Result<(), crate::rpc::RpcError> {
        answer.insert("type".to_owned(), "extension_ui_response".into());
        answer.insert("id".to_owned(), native.into());
        self.connection().send(&Value::Object(answer))
    }

    /// Sends the records of a dialog with the statuses they now have.
    fn show(&self, state: &State, pending: &Pending) {
        let request = record::<RuntimeRequest>(&state.driver, pending.request.clone());
        match request {
            Ok(request) => state.emit(AdapterEvent::RuntimeRequestUpdated {
                thread: Some(pending.thread.clone()),
                request: Box::new(request),
            }),
            Err(error) => tracing::error!(%error, "dropped a runtime request of Pi"),
        }
        state.node(pending.node.clone());
        state.item(pending.item.clone());
    }

    /// Changes the records of a dialog that is over.
    fn close_records(state: &State, pending: &mut Pending, request: &str, record: &str) {
        let now = json!(state.now());
        pending.request["status"] = request.into();
        pending.request["resolvedAt"] = now.clone();
        pending.node["status"] = record.into();
        pending.node["completedAt"] = now.clone();
        pending.item["status"] = record.into();
        pending.item["completedAt"] = now.clone();
        pending.item["updatedAt"] = now;
    }

    pub(super) fn cancel_prompt(&self, state: &State, mut pending: Pending) {
        let mut answer = Map::new();
        answer.insert("cancelled".to_owned(), true.into());
        let _ = self.send_answer(&pending.native, answer);
        Self::close_records(state, &mut pending, "cancelled", "cancelled");
        self.show(state, &pending);
    }

    /// Ends every dialog, and forgets the answers still to be typed in.
    #[allow(clippy::unused_async)]
    pub(super) async fn cancel_prompts(&self, state: &mut State) {
        let pending: Vec<Pending> = state.prompts.drain(..).map(|(_, it)| it).collect();
        for one in pending {
            self.cancel_prompt(state, one);
        }
        state.follow_ups.clear();
    }

    /// `notify`, and the dialogs.
    pub(super) fn ui_request(self: &Arc<Self>, state: &mut State, event: &Value) {
        let Some(method) = text(event, "method") else {
            return;
        };
        let native = text(event, "id");
        if method == "notify" {
            let message = text(event, "message").unwrap_or_default();
            if message.is_empty() {
                return;
            }
            let level = text(event, "notifyType")
                .filter(|level| matches!(*level, "warning" | "error"))
                .unwrap_or("info");
            state.late_notice("notify", message, level);
            return;
        }
        if method == "setWidget" && text(event, "widgetKey") == Some("subagent-async") {
            state.async_widget(event);
            return;
        }
        let method = match method {
            "select" => "select",
            "confirm" => "confirm",
            "input" => "input",
            "editor" => "editor",
            _ => return,
        };
        let Some(native) = native else {
            return;
        };
        let title = text(event, "title");
        let asked = title.unwrap_or_default();
        // The input that takes the user's own words has a blank placeholder;
        // the extension's multi-select input has not.
        if method == "input"
            && text(event, "placeholder") == Some("")
            && let Some(value) = state.follow_up(asked)
        {
            let mut answer = Map::new();
            answer.insert("value".to_owned(), value.into());
            let _ = self.send_answer(native, answer);
            return;
        }
        let approval = format!(
            "{}:{asked}{}",
            talia_prims::js::utf16_len(asked),
            text(event, "message").unwrap_or_default()
        );
        if method == "confirm" && state.approvals.contains(&approval) {
            let mut answer = Map::new();
            answer.insert("confirmed".to_owned(), true.into());
            let _ = self.send_answer(native, answer);
            return;
        }
        let created = state.now();
        // Zero is no timeout, and a negative one has passed already.
        let expires = event["timeout"]
            .as_f64()
            .filter(|timeout| *timeout != 0.0)
            .map(|timeout| {
                #[allow(clippy::cast_possible_truncation)]
                let timeout = timeout.max(0.0) as i64;
                created.epoch_millis().saturating_add(timeout)
            });
        let turn = state.turn();
        let provider_turn = turn.map(|turn| turn.id.clone());
        let id = talia_prims::ids::runtime_request(
            state.driver.as_str(),
            provider_turn.as_ref().map(ProviderTurnId::as_str),
            Some(native),
            &self.instance.host.env.uuids.v4(),
        );
        let Ok(id) = RuntimeRequestId::try_from(id) else {
            return;
        };
        let node_id = derive::approval_node(&id);
        let title = title.unwrap_or(method);
        let thread = turn
            .map(|turn| turn.thread.clone())
            .or_else(|| {
                let thread = state.thread.as_ref()?;
                thread.record.app_thread_id.clone()
            })
            .unwrap_or_else(|| self.thread_id.clone());
        let run = turn.map(|turn| turn.run.clone());
        let root = turn.map(|turn| turn.root_node.clone());
        let provider_thread = state.thread.as_ref().map(|it| it.record.id.clone());
        let native_ref = state.native_ref(native, "strong");
        let confirm = method == "confirm";
        let request = json!({
            "id": id,
            "nodeId": node_id,
            "providerTurnId": provider_turn,
            "nativeRequestRef": native_ref,
            "kind": if confirm { "command" } else { "user_input" },
            "status": "pending",
            "responseCapability": { "type": "live", "providerSessionId": self.session_id },
            "createdAt": created,
            "resolvedAt": null,
        });
        let node = json!({
            "id": node_id,
            "threadId": thread,
            "runId": run,
            "parentNodeId": root,
            "rootNodeId": root.as_ref().unwrap_or(&node_id),
            "kind": if confirm { "approval_request" } else { "user_input_request" },
            "status": "waiting",
            "countsForRun": false,
            "providerThreadId": provider_thread,
            "providerTurnId": provider_turn,
            "nativeItemRef": native_ref,
            "runtimeRequestId": id,
            "checkpointScopeId": null,
            "startedAt": created,
            "completedAt": null,
        });
        let ordinal = state
            .thread
            .as_mut()
            .and_then(|it| it.turn.as_mut())
            .map_or(0, |turn| turn.ordinal(native));
        let mut item = json!({
            "id": derive::approval_turn_item(&id),
            "threadId": thread,
            "runId": run,
            "nodeId": node_id,
            "providerThreadId": provider_thread,
            "providerTurnId": provider_turn,
            "nativeItemRef": native_ref,
            "parentItemId": null,
            "ordinal": ordinal,
            "status": "waiting",
            "title": title,
            "startedAt": created,
            "completedAt": null,
            "updatedAt": created,
            "requestId": id,
        });
        let asked_by_tool = state
            .turn()
            .filter(|_| method == "select")
            .and_then(|turn| ask::single_select(native, title, event, turn.tool_args.values()));
        let (tool_question, custom) = asked_by_tool.unzip();
        if confirm {
            let title = &*asked_title(title);
            item["type"] = "approval_request".into();
            item["requestKind"] = approval_kind(title).into();
            item["prompt"] = text(event, "message").unwrap_or(title).into();
        } else {
            item["type"] = "user_input_request".into();
            let shown = tool_question.unwrap_or_else(|| question(native, method, title, event));
            item["questions"] = json!([shown]);
        }
        let expiry = expires.map(|at| {
            let clock = Arc::clone(&self.instance.host.env.clock);
            let wait = u64::try_from(at - created.epoch_millis()).unwrap_or(0);
            let inject = self.connection().injector();
            let request = id.to_string();
            let sleep = clock.sleep(std::time::Duration::from_millis(wait));
            tokio::spawn(async move {
                sleep.await;
                inject(json!({ "type": "t3.ui_request_expired", "requestId": request }));
            })
            .abort_handle()
        });
        let pending = Pending {
            native: native.to_owned(),
            method,
            approval,
            expires,
            expiry,
            custom,
            thread,
            request,
            node,
            item,
        };
        self.show(state, &pending);
        state.prompts.insert(id, pending);
    }

    /// `respondToRuntimeRequest`.
    pub(super) fn respond(
        &self,
        state: &mut State,
        input: &RequestResponse,
    ) -> Result<(), AdapterError> {
        let failed = |cause: AdapterError| AdapterError::RespondToRequest {
            driver: self.driver().clone(),
            request: input.request_id.clone(),
            cause: Some(Arc::new(cause)),
        };
        let Some(pending) = state.prompts.get(&input.request_id) else {
            let detail = format!("No pending Pi extension request {}", input.request_id);
            return Err(failed(self.protocol(detail)));
        };
        let now = state.now().epoch_millis();
        if pending.expires.is_some_and(|at| now >= at) {
            if let Some(pending) = state.prompts.shift_remove(&input.request_id) {
                self.cancel_prompt(state, pending);
            }
            let detail = format!("Pi extension request {} has expired", input.request_id);
            return Err(failed(self.protocol(detail)));
        }
        let mut answer = response(
            pending.method,
            &pending.native,
            input.decision,
            input.answers.as_ref(),
        );
        let (native, custom) = (pending.native.clone(), pending.custom.clone());
        if let Some(custom) = custom
            && let Some(Value::String(typed)) = answer.get("value")
            && custom.is_own_words(typed)
        {
            let typed = typed.clone();
            let queued = state.follow_ups.entry(custom.follow_up).or_default();
            queued.push_back(typed);
            answer.insert("value".to_owned(), custom.sentinel.into());
        }
        if let Err(error) = self.send_answer(&native, answer) {
            return Err(failed(self.protocol(error.to_string())));
        }
        let Some(mut pending) = state.prompts.shift_remove(&input.request_id) else {
            return Ok(());
        };
        if pending.method == "confirm"
            && input.decision == Some(ProviderApprovalDecision::AcceptForSession)
        {
            state.approvals.insert(pending.approval.clone());
        }
        Self::close_records(state, &mut pending, "resolved", "completed");
        self.show(state, &pending);
        Ok(())
    }
}
