//! What Claude asks while it works: tools, questions and dialogs
//! (`canUseTool`, `onUserDialog`, `onElicitation`, `onStop`).

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_agent_names::stored_call;
use talia_claude_cli::{
    CanUseTool, ElicitationAction, ElicitationHandler, ElicitationRequest, ElicitationResult,
    HandlerError, HookCallback, HookInput, PermissionResult, ToolPermissionRequest,
    UserDialogHandler, UserDialogRequest, UserDialogResult,
};
use talia_kernel::RecordFilter;
use talia_model::*;
use talia_provider::{AdapterError, AdapterEvent, MCP_SERVER, RequestResponse};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::{Shared, State, record};
use crate::adapter::{DRIVER, driver, protocol};
use crate::approvals;
use crate::elicitation;
use crate::policy::never_asks;

const QUESTION: &str = "AskUserQuestion";
const PLAN: &str = "ExitPlanMode";
const ELICITATION: &str = "mcp-elicitation";

/// A question somebody has to answer.
pub(super) enum Pending {
    Approval {
        kind: &'static str,
        answer: oneshot::Sender<(ProviderApprovalDecision, Option<String>)>,
    },
    Questions(oneshot::Sender<Value>),
}

/// What the CLI calls. It does not keep the session alive.
pub(super) struct Handler(pub Weak<Shared>);

/// The three records of one card.
#[derive(Clone)]
pub(super) struct Card {
    node: Node,
    request: RuntimeRequest,
    item: TurnItem,
}

enum Ask<'a> {
    Approval {
        kind: &'static str,
        prompt: String,
        presentation: serde_json::Map<String, Value>,
    },
    Questions {
        questions: Vec<Value>,
        /// Whether there is a tool call in the thread to hang it under.
        has_call: bool,
        _input: &'a Value,
    },
}

fn deny(message: impl Into<String>) -> PermissionResult {
    PermissionResult::Deny {
        message: message.into(),
        interrupt: false,
        classification: None,
    }
}

fn allow(input: Value) -> PermissionResult {
    PermissionResult::Allow {
        updated_input: Some(input),
        updated_permissions: None,
        classification: None,
    }
}

/// What to do about a request, decided under the session's lock.
enum Verdict {
    Now(PermissionResult),
    Approval(
        Box<Card>,
        oneshot::Receiver<(ProviderApprovalDecision, Option<String>)>,
        bool,
    ),
    Questions(Box<Card>, oneshot::Receiver<Value>),
}

impl Shared {
    /// `canUseToolEffect`. `is_call` is false for a dialog, which has no tool
    /// call in the thread.
    async fn permission(
        self: &Arc<Self>,
        request: &ToolPermissionRequest,
        is_call: bool,
        cancel: &CancellationToken,
    ) -> Result<PermissionResult, AdapterError> {
        let verdict = self.judge(request, is_call)?;
        match verdict {
            Verdict::Now(result) => Ok(result),
            Verdict::Questions(card, answer) => {
                let answers = self.wait(*card, answer, cancel).await;
                if cancel.is_cancelled() {
                    return Ok(deny(approvals::CANCELLED));
                }
                let answers = approvals::answers(&answers.unwrap_or(Value::Null));
                let mut updated = serde_json::Map::new();
                if let Some(questions) = request.input.get("questions") {
                    updated.insert("questions".into(), questions.clone());
                }
                updated.insert("answers".into(), Value::Object(answers));
                Ok(allow(Value::Object(updated)))
            }
            Verdict::Approval(card, answer, managed_ceiling) => {
                let answer = self.wait(*card, answer, cancel).await;
                let (decision, feedback) =
                    answer.unwrap_or((ProviderApprovalDecision::Cancel, None));
                Ok(approvals::result(
                    request,
                    decision,
                    feedback.as_deref(),
                    managed_ceiling,
                ))
            }
        }
    }

    /// Shows the call and, where a person has to decide, the card.
    fn judge(
        self: &Arc<Self>,
        request: &ToolPermissionRequest,
        is_call: bool,
    ) -> Result<Verdict, AdapterError> {
        // Claude's answer keeps the name it knows; the card has the stored one.
        let stored = ToolPermissionRequest {
            tool_name: stored_call(&request.tool_name).into_owned(),
            ..request.clone()
        };
        let request = &stored;
        let tool = request.tool_name.as_str();
        let (id, input) = (request.tool_use_id.as_str(), &request.input);
        if self.lock().events.active_turn().is_none() {
            return Ok(Verdict::Now(deny(
                "Claude V2 adapter has no active turn for this tool request.",
            )));
        }
        let held = self.lock().events.holds_output();
        if is_call && (tool == "Agent" || !held) {
            self.update(|state, now| state.events.tool_requested(id, tool, input, now));
        }
        let needs_person = tool == QUESTION || self.lock().requires_approval();
        if held && tool != PLAN && needs_person {
            // Claude acknowledges the prompt only after the answer.
            self.update(|state, now| state.events.release_held(now));
            if is_call && tool != "Agent" {
                self.update(|state, now| state.events.tool_requested(id, tool, input, now));
            }
        }

        if tool == QUESTION {
            let (send, receive) = oneshot::channel();
            let ask = Ask::Questions {
                questions: approvals::questions(input),
                has_call: is_call,
                _input: input,
            };
            let card = self.show(id, ask, |_| Pending::Questions(send))?;
            return Ok(Verdict::Questions(Box::new(card), receive));
        }
        if tool == PLAN {
            self.update(|state, now| state.events.plan_proposed(id, input, now));
            return Ok(Verdict::Now(deny(
                "The client captured your proposed plan. Stop here and wait for the user's feedback or implementation request in a later turn.",
            )));
        }

        let (runtime, policy, active_mode) = {
            let state = self.lock();
            let runtime = state
                .events
                .active_turn()
                .map(|(_, turn)| turn.input.runtime_policy.clone());
            let live = state.live.as_ref();
            (
                runtime,
                live.map(|live| live.policy.clone()),
                live.map(|live| live.mode.clone()).unwrap_or_default(),
            )
        };
        let (Some(runtime), Some(policy)) = (runtime, policy) else {
            return Ok(Verdict::Now(deny(
                "Claude V2 adapter has no active turn for this tool request.",
            )));
        };
        if runtime.interaction_mode == ProviderInteractionMode::Plan && never_asks(&runtime) {
            return Ok(Verdict::Now(deny(
                "This tool requires approval in Plan mode, but approvals are disabled for this thread.",
            )));
        }
        if !policy.requires_approval() {
            return Ok(Verdict::Now(allow(input.clone())));
        }
        if let Some(refusal) = approvals::removal_refusal(request, &active_mode) {
            return Ok(Verdict::Now(deny(refusal)));
        }
        let kind = approvals::request_kind(tool);
        let prompt = approvals::prompt(request);
        let presentation = approvals::presentation(policy.permission_mode, &prompt, request);
        let (send, receive) = oneshot::channel();
        let ask = Ask::Approval {
            kind,
            prompt,
            presentation,
        };
        let card = self.show(id, ask, |_| Pending::Approval { kind, answer: send })?;
        let managed = runtime.max_runtime_mode.is_some();
        Ok(Verdict::Approval(Box::new(card), receive, managed))
    }

    /// Registers the request, then shows its card: an answer can only follow.
    fn show(
        &self,
        native: &str,
        ask: Ask<'_>,
        pending: impl FnOnce(&Card) -> Pending,
    ) -> Result<Card, AdapterError> {
        let mut state = self.lock();
        let now = self.adapter.host.env.now();
        let uuid = self.adapter.host.env.uuids.v4();
        let card = card(&mut state, native, ask, now, &uuid)?;
        let pending = pending(&card);
        let waits = (card.clone(), pending);
        state.requests.insert(card.request.id.clone(), waits);
        card.emit(&state);
        Ok(card)
    }

    /// The answer, or `None` when Claude no longer wants one; the card is then
    /// closed, because nothing would read an answer to it.
    async fn wait<T>(
        &self,
        card: Card,
        answer: oneshot::Receiver<T>,
        cancel: &CancellationToken,
    ) -> Option<T> {
        let answered = tokio::select! {
            biased;
            answer = answer => answer.ok(),
            () = cancel.cancelled() => None,
        };
        let mut state = self.lock();
        state.requests.shift_remove(&card.request.id);
        if answered.is_none() {
            let now = self.adapter.host.env.now();
            card.cancel(&state, now);
        }
        answered
    }

    /// `onElicitation`: an MCP server asks the person something.
    async fn elicitation(
        self: &Arc<Self>,
        request: &ElicitationRequest,
        request_id: &str,
        cancel: &CancellationToken,
    ) -> Result<ElicitationResult, AdapterError> {
        let answer = |action| ElicitationResult {
            action,
            content: None,
        };
        if cancel.is_cancelled() {
            return Ok(answer(ElicitationAction::Cancel));
        }
        let accepted = elicitation::acceptance(request);
        let grant = (request.server_name.clone(), request.message.clone());
        let (thread, granted) = {
            let state = self.lock();
            let turn = state.events.active_turn();
            (
                turn.map(|(_, turn)| turn.input.thread_id.clone()),
                state.allowed_servers.contains(&grant),
            )
        };
        let running = thread.is_some();
        let (Some(content), Some(thread)) = (accepted, thread) else {
            // No card was shown, so nobody chose: `decline` would be a
            // person's no, `cancel` says it may be asked another way.
            tracing::warn!(
                server = %request.server_name,
                mode = request.mode.as_deref(),
                running,
                "Cancelled an MCP elicitation the approval card cannot answer"
            );
            return Ok(answer(ElicitationAction::Cancel));
        };
        let accept = || ElicitationResult {
            action: ElicitationAction::Accept,
            content: Some(content.clone()),
        };
        // Talia's own tools leave what they ask with the thread's MCP session
        // while they wait. A request is talia's when it is one of those,
        // whatever a server calls itself; it is never given for a session.
        let approvals = &self.adapter.host.mcp.approvals;
        let own = (request.server_name == MCP_SERVER)
            .then(|| approvals.find(&thread, &request.message))
            .flatten();
        let offered = own.is_none() && elicitation::offers_session(request);
        if offered && granted {
            return Ok(accept());
        }
        // Claude waits for this answer, so what was held for the echo of the
        // prompt has to show now.
        if self.lock().events.holds_output() {
            self.update(|state, now| state.events.release_held(now));
        }
        let (send, receive) = oneshot::channel();
        let mut presentation = elicitation::presentation(request, offered);
        if let Some(own) = &own {
            // Talia asking is the app itself: there is no other app to name.
            presentation.remove("appName");
            if let Some(hooks) = &own.push_hooks {
                presentation.insert("pushHooks".into(), json!(hooks));
            }
        }
        let ask = Ask::Approval {
            kind: ELICITATION,
            prompt: request.message.clone(),
            presentation,
        };
        let native = format!("{ELICITATION}:{request_id}");
        let card = self.show(&native, ask, |_| Pending::Approval {
            kind: ELICITATION,
            answer: send,
        })?;
        let decision = self.wait(card, receive, cancel).await;
        let decision = decision.map(|(decision, _)| decision);
        // The person's answer in the app is what talia's own tool goes by, so
        // it is left with the request before the CLI carries a reply back.
        if let Some(own) = &own {
            let approved = matches!(
                decision,
                Some(ProviderApprovalDecision::Accept | ProviderApprovalDecision::AcceptForSession)
            );
            approvals.answer(&thread, own, approved);
        }
        Ok(match decision {
            Some(ProviderApprovalDecision::AcceptForSession) => {
                // Nobody checks the decision against the card, so it is here.
                if offered {
                    self.lock().allowed_servers.insert(grant);
                }
                accept()
            }
            Some(ProviderApprovalDecision::Accept) => accept(),
            // Never nothing: the server would be left waiting.
            Some(ProviderApprovalDecision::Cancel) | None => answer(ElicitationAction::Cancel),
            Some(_) => answer(ElicitationAction::Decline),
        })
    }

    /// `respondToRuntimeRequest`.
    pub(super) fn respond(&self, input: RequestResponse) -> Result<(), AdapterError> {
        let failed = |detail: String| AdapterError::RespondToRequest {
            driver: driver(),
            request: input.request_id.clone(),
            cause: Some(Arc::new(protocol(detail))),
        };
        let mut state = self.lock();
        let kind = match state.requests.get(&input.request_id) {
            None => {
                return Err(failed(format!(
                    "No pending Claude runtime request {}.",
                    input.request_id
                )));
            }
            Some((_, Pending::Approval { kind, .. })) => Some(*kind),
            Some((_, Pending::Questions(_))) => None,
        };
        if let (Some(kind), None) = (kind, &input.decision) {
            return Err(failed(format!(
                "Claude {kind} request {} requires an approval decision.",
                input.request_id
            )));
        }
        // Whoever waits may be gone already; then the card is closed too.
        match (
            state.requests.shift_remove(&input.request_id),
            input.decision,
        ) {
            (Some((_, Pending::Approval { answer, .. })), Some(decision)) => {
                let _ = answer.send((decision, input.feedback));
            }
            (Some((_, Pending::Questions(answer))), _) => {
                let _ = answer.send(input.answers.unwrap_or_else(|| json!({})));
            }
            _ => {}
        }
        Ok(())
    }

    /// `onUserDialog`: Claude asks whether to compact an old, long session
    /// before it goes on.
    async fn dialog(
        self: &Arc<Self>,
        request: UserDialogRequest,
        request_id: &str,
        cancel: &CancellationToken,
    ) -> Result<UserDialogResult, AdapterError> {
        if request.dialog_kind != "resume_return" {
            return Ok(UserDialogResult::Cancelled);
        }
        if self.adapter.instance.settings.idle_compaction == "off" {
            return Ok(UserDialogResult::Completed("continue".into()));
        }
        let (input, question) = approvals::resume_question(&request.payload);
        let request: ToolPermissionRequest = record(json!({
            "tool_name": QUESTION,
            "input": input,
            "tool_use_id": request.tool_use_id.as_deref().unwrap_or(request_id),
        }))?;
        let PermissionResult::Allow { updated_input, .. } =
            self.permission(&request, false, cancel).await?
        else {
            return Ok(UserDialogResult::Cancelled);
        };
        let answer = updated_input
            .as_ref()
            .and_then(|input| input.get("answers")?.get(&question)?.as_str());
        Ok(UserDialogResult::Completed(
            match answer {
                Some(approvals::COMPACT) => "compact",
                Some(approvals::NEVER_ASK) => "never",
                _ => "continue",
            }
            .into(),
        ))
    }
}

impl State {
    /// The session ends. Dropping the answers' senders ends the waits.
    pub(super) fn cancel_requests(&mut self, now: Timestamp) {
        for (_, (card, _)) in std::mem::take(&mut self.requests) {
            card.cancel(self, now);
        }
    }

    fn requires_approval(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.policy.requires_approval())
    }
}

/// `buildApprovalRequestArtifacts`.
fn card(
    state: &mut State,
    native: &str,
    ask: Ask<'_>,
    now: Timestamp,
    uuid: &str,
) -> Result<Card, AdapterError> {
    let ordinal = state
        .events
        .item_ordinal(&format!("{native}:approval:{native}"));
    let (Some((turn_id, turn)), Some(ordinal)) = (state.events.active_turn(), ordinal) else {
        return Err(protocol("The Claude turn ended"));
    };
    let input = &turn.input;
    let thread = &input.provider_thread;
    let Some(session) = &thread.provider_session_id else {
        return Err(protocol(format!(
            "Provider thread {} is missing a provider session id.",
            thread.id
        )));
    };
    let request_id: RuntimeRequestId = record(Value::from(talia_prims::ids::runtime_request(
        DRIVER,
        Some(turn_id.as_str()),
        Some(native),
        uuid,
    )))?;
    let node_id = derive::approval_node(&request_id);
    let native_ref = json!({ "driver": DRIVER, "nativeId": native, "strength": "strong" });
    let (node_kind, request_kind, parent) = match &ask {
        Ask::Approval { kind, .. } => ("approval_request", *kind, None),
        Ask::Questions { has_call, .. } => (
            "user_input_request",
            "user_input",
            (!has_call).then(|| input.root_node_id.clone()),
        ),
    };
    let parent = parent.unwrap_or_else(|| derive::node_from_provider_item(&driver(), native));

    let node = record(json!({
        "id": node_id,
        "threadId": input.thread_id,
        "runId": input.run_id,
        "parentNodeId": parent,
        "rootNodeId": input.root_node_id,
        "kind": node_kind,
        "status": "waiting",
        "countsForRun": false,
        "providerThreadId": thread.id,
        "providerTurnId": turn_id,
        "nativeItemRef": native_ref,
        "runtimeRequestId": request_id,
        "checkpointScopeId": null,
        "startedAt": now,
        "completedAt": null,
    }))?;
    let mut capability = json!({ "type": "live", "providerSessionId": session });
    if matches!(ask, Ask::Approval { kind, .. } if kind != ELICITATION) {
        capability["supportsFeedback"] = true.into();
    }
    let request = record(json!({
        "id": request_id,
        "nodeId": node_id,
        "providerTurnId": turn_id,
        "nativeRequestRef": native_ref,
        "kind": request_kind,
        "status": "pending",
        "responseCapability": capability,
        "createdAt": now,
        "resolvedAt": null,
    }))?;
    let mut item = json!({
        "id": derive::approval_turn_item(&request_id),
        "threadId": input.thread_id,
        "runId": input.run_id,
        "nodeId": node_id,
        "providerThreadId": thread.id,
        "providerTurnId": turn_id,
        "nativeItemRef": native_ref,
        "parentItemId": null,
        "ordinal": ordinal,
        "status": "waiting",
        "title": null,
        "startedAt": now,
        "completedAt": null,
        "updatedAt": now,
        "requestId": request_id,
    });
    match ask {
        Ask::Approval {
            kind,
            prompt,
            presentation,
        } => {
            item["type"] = "approval_request".into();
            item["requestKind"] = kind.into();
            item["prompt"] = prompt.into();
            for (key, value) in presentation {
                item[key] = value;
            }
        }
        Ask::Questions { questions, .. } => {
            item["type"] = "user_input_request".into();
            item["questions"] = questions.into();
        }
    }
    Ok(Card {
        node,
        request,
        item: record(item)?,
    })
}

fn item_event(item: TurnItem) -> AdapterEvent {
    AdapterEvent::TurnItemUpdated {
        item: Box::new(item),
        rate_limited: None,
        retry_model: None,
        session_scoped: false,
    }
}

impl Card {
    /// Closes the card: nobody waits for an answer.
    fn cancel(self, state: &State, now: Timestamp) {
        let asks_for_a_server = matches!(
            &self.item,
            TurnItem::ApprovalRequest(item) if json!(item.request_kind) == ELICITATION
        );
        if let Ok(card) = self.cancelled(now) {
            let request = AdapterEvent::RuntimeRequestUpdated {
                thread: None,
                request: Box::new(card.request),
            };
            let node = AdapterEvent::NodeUpdated(Box::new(card.node));
            let item = item_event(card.item);
            // Upstream closes the card of a server's question in another order.
            let events = if asks_for_a_server {
                [node, item, request]
            } else {
                [request, node, item]
            };
            for event in events {
                state.emit(event);
            }
        }
    }

    fn emit(&self, state: &State) {
        state.emit(AdapterEvent::NodeUpdated(Box::new(self.node.clone())));
        state.emit(AdapterEvent::RuntimeRequestUpdated {
            thread: None,
            request: Box::new(self.request.clone()),
        });
        state.emit(item_event(self.item.clone()));
    }

    /// The card once Claude withdrew its question.
    fn cancelled(self, now: Timestamp) -> Result<Self, AdapterError> {
        fn with<T: serde::Serialize + serde::de::DeserializeOwned>(
            of: &T,
            now: Timestamp,
            times: &[&str],
        ) -> Result<T, AdapterError> {
            let mut value = serde_json::to_value(of).unwrap_or_default();
            value["status"] = "cancelled".into();
            for key in times {
                value[*key] = json!(now);
            }
            record(value)
        }
        Ok(Self {
            node: with(&self.node, now, &["completedAt"])?,
            request: with(&self.request, now, &["resolvedAt"])?,
            item: with(&self.item, now, &["completedAt", "updatedAt"])?,
        })
    }
}

impl Handler {
    fn session(&self) -> Result<Arc<Shared>, HandlerError> {
        self.0
            .upgrade()
            .ok_or_else(|| HandlerError("The Claude session is closed.".into()))
    }
}

fn failed(error: AdapterError) -> HandlerError {
    HandlerError(error.to_string())
}

#[async_trait]
impl CanUseTool for Handler {
    async fn can_use_tool(
        &self,
        request: ToolPermissionRequest,
        cancel: CancellationToken,
    ) -> Result<Option<PermissionResult>, HandlerError> {
        let session = self.session()?;
        let result = session.permission(&request, true, &cancel).await;
        result.map(Some).map_err(failed)
    }
}

#[async_trait]
impl UserDialogHandler for Handler {
    async fn show(
        &self,
        request: UserDialogRequest,
        request_id: String,
        cancel: CancellationToken,
    ) -> Result<Option<UserDialogResult>, HandlerError> {
        let session = self.session()?;
        let result = session.dialog(request, &request_id, &cancel).await;
        result.map(Some).map_err(failed)
    }
}

#[async_trait]
impl ElicitationHandler for Handler {
    async fn elicit(
        &self,
        request: ElicitationRequest,
        request_id: String,
        cancel: CancellationToken,
    ) -> Result<Option<ElicitationResult>, HandlerError> {
        let session = self.session()?;
        let result = session.elicitation(&request, &request_id, &cancel).await;
        result.map(Some).map_err(failed)
    }
}

/// The `Stop` hook. It lists the jobs Claude has scheduled, which no other line
/// does. It also ends the turn when a goal is active and a delegated task will
/// wake the thread: Claude Code holds back its goal's hook for its own
/// background tasks only, so the goal would ask again and again meanwhile.
#[async_trait]
impl HookCallback for Handler {
    async fn call(
        &self,
        input: HookInput,
        _tool_use_id: Option<String>,
        _cancel: CancellationToken,
    ) -> Result<Option<Value>, HandlerError> {
        if input.event() != "Stop" {
            return Ok(Some(json!({})));
        }
        let Some(shared) = self.0.upgrade() else {
            return Ok(Some(json!({})));
        };
        let goal = {
            let mut state = shared.lock();
            if let Some(crons) = input.session_crons() {
                state.events.session_crons(crons);
            }
            state.events.goal_thread()
        };
        if let Some(thread_id) = goal
            && shared.will_be_woken(&thread_id).await
        {
            return Ok(Some(json!({"continue": false})));
        }
        Ok(Some(json!({})))
    }
}

impl Shared {
    /// Whether the result of a delegated task will still wake the thread
    /// (`hasPendingWake`). What cannot be read wakes nothing.
    async fn will_be_woken(&self, thread_id: &ThreadId) -> bool {
        let Some(reads) = &self.adapter.host.reads else {
            return false;
        };
        let fields = [RecordField::Runs, RecordField::Subagents];
        let records = reads.thread_records(thread_id, &fields, RecordFilter::default());
        records.await.is_ok_and(|records| {
            let runs = &records.runs;
            talia_rules::delegated_task_will_wake(&records.thread, runs, &records.subagents)
        })
    }
}
