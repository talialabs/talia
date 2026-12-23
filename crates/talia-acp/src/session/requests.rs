//! What the agent asks for while it works: permissions, questions, files.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::ProviderApprovalDecision;
use talia_model::*;
use talia_prims::uuid;
use talia_provider::{AdapterError, AdapterEvent, RequestResponse};

use super::background::Waker;
use super::{Shared, State};
use crate::error::{AcpError, METHOD_NOT_FOUND};
use crate::flavor::{Boundary, BoundaryState, Form, SharedFlavor};
use crate::form;
use crate::js::{Object, object, text as text_of};
use crate::permission::{self, card_kind, option_of, outcome, with_changed_paths, with_tracked};
use crate::policy::{Disposition, Policy};
use crate::runtime::Runtime;

/// Approvals the user gave for longer than one request
/// (`makeAcpClientPolicyGrants`).
#[derive(Debug, Default)]
pub(super) struct Grants {
    pub session: bool,
    pub turn: Option<ProviderTurnId>,
}

pub(super) enum Reply {
    Approval {
        options: Vec<Value>,
        kind: String,
        offered: Option<Vec<Value>>,
    },
    Form(Form),
}

/// A request the user has yet to answer.
pub(super) struct Request {
    runtime: Arc<Runtime>,
    wire: Value,
    thread: ThreadId,
    turn: ProviderTurnId,
    /// The records, to be written once more when the request is given up.
    record: Value,
    node: Value,
    item: Value,
    reply: Reply,
}

struct Asked<'a> {
    /// Of the timeline item.
    item: String,
    /// The id the agent gave the request.
    native: String,
    kind: &'static str,
    fields: Object,
    runtime: &'a Arc<Runtime>,
    wire: Value,
    reply: Reply,
}

impl Request {
    fn answer(&self, answer: Value) {
        self.runtime.respond(self.wire.clone(), Ok(answer));
    }

    fn give_up(&self) {
        self.answer(match &self.reply {
            Reply::Approval { .. } => outcome(None),
            Reply::Form(form) => (form.respond)(None),
        });
    }
}

impl State {
    /// Whether a request of this session can be taken up at all. Without a
    /// turn nobody works on the thread and nothing would show the request,
    /// after Stop nothing is allowed any more, and another session than the
    /// open one is not the thread's.
    fn takes_requests(&self, session: Option<&str>) -> bool {
        let running = self.turn.as_ref().is_some_and(|turn| !turn.interrupted);
        running
            && session.is_none_or(|session| {
                self.active.as_deref() == Some(session) || self.work.children.knows(session)
            })
    }

    /// Gives up what the user has not answered (`cancelPendingRuntimeRequests`).
    pub(super) fn cancel_requests(&mut self, out: &mut Vec<AdapterEvent>, now: Timestamp) {
        for (_, mut request) in std::mem::take(&mut self.requests) {
            request.give_up();
            let mut emit = super::Emit {
                names: &self.names,
                now,
                out,
            };
            request.record["status"] = json!("cancelled");
            request.record["resolvedAt"] = json!(now);
            emit.request(&request.thread, request.record);
            request.node["status"] = json!("cancelled");
            request.node["completedAt"] = json!(now);
            emit.node(request.node);
            for (key, value) in [
                ("status", json!("cancelled")),
                ("completedAt", json!(now)),
                ("updatedAt", json!(now)),
            ] {
                request.item[key] = value;
            }
            emit.item(request.item);
        }
    }

    /// Shows a request in the timeline (`beginApprovalRequest`,
    /// `beginUserInputRequest`).
    fn ask(
        &mut self,
        asked: Asked<'_>,
        id: impl FnOnce(&ProviderTurnId) -> RuntimeRequestId,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        let session = self.session.id.clone();
        self.with_turn(out, now, |state, turn, emit| {
            turn.close_texts(emit);
            let id = id(&turn.id);
            let approval = matches!(asked.reply, Reply::Approval { .. });
            let (node, item) = if approval {
                (derive::approval_node(&id), derive::approval_turn_item(&id))
            } else {
                (emit.names.node(&asked.item), emit.names.item(&asked.item))
            };
            let kind = if approval {
                "approval_request"
            } else {
                "user_input_request"
            };
            let native = emit
                .names
                .native(if approval { &asked.native } else { &asked.item }, "weak");
            let record = json!({
                "id": id,
                "nodeId": node,
                "providerTurnId": turn.id,
                "nativeRequestRef": emit.names.native(&asked.native, "weak"),
                "kind": asked.kind,
                "status": "pending",
                "responseCapability": {"type": "live", "providerSessionId": session},
                "createdAt": now,
                "resolvedAt": null,
            });
            let node = json!({
                "id": node,
                "threadId": turn.input.thread_id,
                "runId": turn.input.run_id,
                "parentNodeId": turn.input.root_node_id,
                "rootNodeId": turn.input.root_node_id,
                "kind": kind,
                "status": "waiting",
                "countsForRun": false,
                "providerThreadId": turn.input.provider_thread.id,
                "providerTurnId": turn.id,
                "nativeItemRef": native,
                "runtimeRequestId": id,
                "checkpointScopeId": null,
                "startedAt": now,
                "completedAt": null,
            });
            let mut item = json!({
                "id": item,
                "threadId": turn.input.thread_id,
                "runId": turn.input.run_id,
                "nodeId": node["id"],
                "providerThreadId": turn.input.provider_thread.id,
                "providerTurnId": turn.id,
                "nativeItemRef": native,
                "parentItemId": null,
                "ordinal": turn.ordinal(&asked.item),
                "status": "waiting",
                "title": null,
                "startedAt": now,
                "completedAt": null,
                "updatedAt": now,
                "type": kind,
                "requestId": id,
            });
            if let Value::Object(item) = &mut item {
                item.extend(asked.fields);
            }
            emit.node(node.clone());
            emit.request(&turn.input.thread_id, record.clone());
            emit.item(item.clone());
            let request = Request {
                runtime: Arc::clone(asked.runtime),
                wire: asked.wire,
                thread: turn.input.thread_id.clone(),
                turn: turn.id.clone(),
                record,
                node,
                item,
                reply: asked.reply,
            };
            state.requests.insert(id, request);
        });
    }
}

impl Shared {
    fn request_id(&self, turn: &ProviderTurnId, native: &str) -> RuntimeRequestId {
        let uuid = uuid::v4(&*self.adapter.host.random);
        let driver = self.adapter.driver.as_str();
        let id =
            talia_prims::ids::runtime_request(driver, Some(turn.as_str()), Some(native), &uuid);
        RuntimeRequestId::try_from(id).expect("a made id is not blank")
    }

    /// A request of the agent.
    pub(super) fn asked(
        self: &Arc<Self>,
        runtime: &Arc<Runtime>,
        id: Value,
        method: &str,
        params: Object,
    ) {
        match method {
            "session/request_permission" => self.permission(runtime, id, &params),
            "elicitation/create" | "session/elicitation" => self.elicitation(runtime, id, &params),
            "fs/read_text_file" => self.read_file(runtime, id, params),
            _ if self.terminal(runtime, &id, method, &params) => {}
            _ => {
                let error =
                    AcpError::request(METHOD_NOT_FOUND, format!("Method not found: {method}"));
                runtime.respond(id, Err(error));
            }
        }
    }

    fn read_file(self: &Arc<Self>, runtime: &Arc<Runtime>, id: Value, params: Object) {
        let shared = Arc::clone(self);
        let flavor = Arc::clone(&self.adapter.flavor);
        let runtime = Arc::clone(runtime);
        let policy = self.lock().policy.clone();
        tokio::task::spawn_blocking(move || {
            let refused = || {
                let text = "Method not found: fs/read_text_file";
                Err(AcpError::request(METHOD_NOT_FOUND, text))
            };
            let answer = flavor.read_file(&params, &policy).unwrap_or_else(refused);
            let path = text_of(&params, "path").unwrap_or("");
            let served = answer.is_ok();
            let report = shared
                .rewritten(|rewrite| rewrite.read(path, served))
                .flatten();
            if let Some(later) = report.and_then(|report| shared.receive(&runtime, &report)) {
                tokio::spawn(later);
            }
            runtime.respond(id, answer);
        });
    }

    fn permission(self: &Arc<Self>, runtime: &Arc<Runtime>, id: Value, sent: &Object) {
        let flavor = &self.adapter.flavor;
        let waits = self.update(|state, out, now| {
            let session = text_of(sent, "sessionId").unwrap_or("").to_owned();
            if !state.takes_requests(Some(&session)) {
                // Such an agent asks with no turn too, and what the mode
                // settles is settled then.
                if state.work.follows
                    && state.turn.is_none()
                    && !state.background.stopped
                    && state.active.as_deref() == Some(&session)
                    && let Some(answer) = settled_by_mode(flavor, &state.policy, sent)
                {
                    runtime.respond(id, Ok(answer));
                    return false;
                }
                let request = (&id, "session/request_permission", sent);
                if state.keep_waiting(flavor, Some(&session), runtime, request) {
                    return true;
                }
                runtime.respond(id, Ok(outcome(None)));
                return false;
            }
            let empty = Object::new();
            let call = object(sent.get("toolCall")).unwrap_or(&empty);
            let native = text_of(call, "toolCallId").unwrap_or("").to_owned();
            let turn = state.turn.as_ref();
            let tracked = turn.and_then(|turn| turn.tools.get(&native)).cloned();
            let request = with_tracked(sent, tracked.as_ref());
            if let Some(form) = flavor.question(&request) {
                state.boundary_request(Some(&request), tracked.is_some(), out, now);
                let asked = Asked {
                    item: format!("{session}:question:{native}"),
                    native: native.clone(),
                    kind: "user_input",
                    fields: questions(&form),
                    runtime,
                    wire: id,
                    reply: Reply::Form(form),
                };
                state.ask(asked, |turn| self.request_id(turn, &native), out, now);
                return false;
            }
            let disposition = flavor.permission(
                &state.policy,
                &with_changed_paths(&request, tracked.as_ref()),
            );
            let options = request.get("options").and_then(Value::as_array);
            let mut options = options.cloned().unwrap_or_default();
            options.retain(|option| flavor.answers_with(option));
            match disposition {
                Disposition::Allow => {
                    // `allow_always` can outlast the session.
                    let option = option_of(&options, "accept");
                    let option = option.or_else(|| option_of(&options, "acceptForSession"));
                    runtime.respond(id, Ok(outcome(option)));
                    return false;
                }
                Disposition::Deny => {
                    runtime.respond(id, Ok(outcome(option_of(&options, "decline"))));
                    return false;
                }
                Disposition::Ask => {}
            }
            state.boundary_request(Some(&request), tracked.is_some(), out, now);
            let shown = permission::parse(&request);
            let card = flavor.card(&request, shown.detail.as_deref(), tracked.as_ref());
            let kind = card.kind.unwrap_or_else(|| card_kind(&shown.kind));
            let offered = flavor.card_options(&request);
            let mut fields = Object::new();
            fields.insert("requestKind".to_owned(), json!(kind));
            crate::js::put(&mut fields, "prompt", card.prompt.or(shown.detail));
            crate::js::put(&mut fields, "options", offered.clone());
            let turn = state
                .turn
                .as_ref()
                .map(|turn| turn.native.clone())
                .unwrap_or_default();
            let asked = Asked {
                item: format!("{turn}:approval:{native}"),
                native: native.clone(),
                kind,
                fields,
                runtime,
                wire: id,
                reply: Reply::Approval {
                    options,
                    kind: shown.kind,
                    offered,
                },
            };
            state.ask(asked, |turn| self.request_id(turn, &native), out, now);
            false
        });
        if waits {
            self.offer(Waker::Provider);
        }
    }

    fn elicitation(self: &Arc<Self>, runtime: &Arc<Runtime>, id: Value, params: &Object) {
        if text_of(params, "mode") == Some("url") {
            return self.page(runtime, id, params);
        }
        let flavor = &self.adapter.flavor;
        let schema = params
            .get("requestedSchema")
            .filter(|_| text_of(params, "mode") == Some("form"));
        let form = schema.and_then(|schema| match flavor.elicitation(params) {
            Some(form) => Some(form::with_optional_choices(form, schema)),
            None => form::general(schema, params),
        });
        let Some(form) = form else {
            runtime.respond(id, Ok(json!({"action": "decline"})));
            return;
        };
        let waits = self.update(|state, out, now| {
            // A request that names no session is one of the open session.
            let session = text_of(params, "sessionId");
            if !state.takes_requests(session) {
                let request = (&id, "elicitation/create", params);
                if state.keep_waiting(flavor, session, runtime, request) {
                    return true;
                }
                runtime.respond(id, Ok(json!({"action": "cancel"})));
                return false;
            }
            state.boundary_request(None, false, out, now);
            let ordinal = state.elicitations;
            state.elicitations += 1;
            let turn = state
                .turn
                .as_ref()
                .map(|turn| turn.native.clone())
                .unwrap_or_default();
            let native = format!("{turn}:elicitation:{ordinal}");
            let asked = Asked {
                item: native.clone(),
                native: native.clone(),
                kind: "user_input",
                fields: questions(&form),
                runtime,
                wire: id,
                reply: Reply::Form(form),
            };
            state.ask(asked, |turn| self.request_id(turn, &native), out, now);
            false
        });
        if waits {
            self.offer(Waker::Provider);
        }
    }

    /// A page to open is no card of the thread: the flavor asks for it where
    /// it can be asked.
    fn page(&self, runtime: &Arc<Runtime>, id: Value, params: &Object) {
        let Some(asked) = self.adapter.flavor.open_url(params) else {
            runtime.respond(id, Ok(json!({"action": "decline"})));
            return;
        };
        let ended = runtime.until_gone();
        // Held weakly: a session that is given up takes its agent with it.
        let runtime = Arc::downgrade(runtime);
        tokio::spawn(async move {
            let accepted = tokio::select! {
                () = ended => return,
                accepted = asked => accepted,
            };
            if let Some(runtime) = runtime.upgrade() {
                let action = if accepted { "accept" } else { "decline" };
                runtime.respond(id, Ok(json!({"action": action})));
            }
        });
    }

    /// `respondToRuntimeRequest`. The caller writes the answered records.
    pub(super) fn respond(&self, input: RequestResponse) -> Result<(), AdapterError> {
        let id = &input.request_id;
        let failed = |detail: String| AdapterError::RespondToRequest {
            driver: self.adapter.driver.clone(),
            request: id.clone(),
            cause: Some(Arc::new(self.adapter.protocol(detail))),
        };
        self.update(|state, out, now| {
            let Some(request) = state.requests.get(id) else {
                return Err(failed(format!("No pending ACP runtime request {id}")));
            };
            let answer = match &request.reply {
                Reply::Form(form) => (form.respond)(object(input.answers.as_ref())),
                Reply::Approval {
                    options,
                    kind,
                    offered,
                } => {
                    let Some(decision) = input.decision else {
                        return Err(failed(format!(
                            "ACP approval request {id} requires a decision"
                        )));
                    };
                    let mut decision = match decision {
                        ProviderApprovalDecision::Accept => "accept",
                        ProviderApprovalDecision::AcceptForSession => "acceptForSession",
                        ProviderApprovalDecision::Cancel => "cancel",
                        _ => "decline",
                    };
                    // A card that did not offer the whole session cannot be
                    // answered with it.
                    let offers = offered.as_ref().is_none_or(|offered| {
                        offered
                            .iter()
                            .any(|option| option["decision"] == "acceptForSession")
                    });
                    if decision == "acceptForSession" && !offers {
                        decision = "accept";
                    }
                    if kind == "execute" && decision == "acceptForSession" {
                        state.grants.session = true;
                    } else if kind == "execute" && decision == "accept" {
                        state.grants.turn = Some(request.turn.clone());
                    }
                    let given_up = decision == "cancel";
                    outcome((!given_up).then(|| option_of(options, decision)).flatten())
                }
            };
            request.answer(answer);
            state.requests.shift_remove(id);
            state.resumed(&self.adapter.flavor, now.epoch_millis());
            state.settle_work(self, out, now);
            Ok(())
        })
    }
}

/// The answer the mode of the session gives to a permission, if it gives one.
fn settled_by_mode(flavor: &SharedFlavor, policy: &Policy, sent: &Object) -> Option<Value> {
    let request = with_tracked(sent, None);
    if flavor.question(&request).is_some() {
        return None;
    }
    let options = request.get("options").and_then(Value::as_array);
    let options = options.map_or(&[][..], Vec::as_slice);
    let option = match flavor.permission(policy, &with_changed_paths(&request, None)) {
        Disposition::Allow => {
            option_of(options, "accept").or_else(|| option_of(options, "acceptForSession"))
        }
        Disposition::Deny => option_of(options, "decline"),
        Disposition::Ask => return None,
    };
    Some(outcome(option))
}

fn questions(form: &Form) -> Object {
    let mut fields = Object::new();
    fields.insert("questions".to_owned(), json!(form.questions));
    fields
}

impl State {
    /// A question of the agent can tell that it read what was sent to it.
    fn boundary_request(
        &mut self,
        request: Option<&Object>,
        known_call: bool,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) {
        self.with_turn(out, now, |_, turn, emit| {
            let state = BoundaryState {
                is_output: false,
                pending_steers: !turn.steers.is_empty(),
                reply_complete: turn.completed_step.is_some(),
                known_call,
            };
            let action = turn
                .boundary
                .as_mut()
                .map(|boundary| boundary.permission(request, state));
            if action == Some(Boundary::Release) {
                turn.release_steers(emit);
            }
        });
    }
}
