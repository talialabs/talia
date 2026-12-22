//! What Codex asks while it works: approvals and questions.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_codex_client::{Error, RequestError};
use talia_model::*;
use talia_provider::{AdapterError, RequestResponse};
use tokio::sync::oneshot;

use super::{Shared, State, TEN_SECONDS};
use crate::adapter::{driver, protocol};
use crate::approvals;

/// Somebody waits for a person.
pub(super) enum Waiting {
    Approval {
        kind: &'static str,
        answer: oneshot::Sender<ProviderApprovalDecision>,
    },
    Questions(oneshot::Sender<Value>),
}

/// Forgets the request when nobody waits for it any more, which is also when
/// Codex settled it itself.
struct Registered<'a>(&'a Shared, RuntimeRequestId);

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.0.lock().requests.remove(&self.1);
    }
}

fn refuse(detail: impl Into<String>) -> Error {
    RequestError::internal(detail).into()
}

fn decision_text(decision: ProviderApprovalDecision) -> Value {
    match decision {
        // Codex has no word for it.
        ProviderApprovalDecision::AcceptAlways => json!("acceptForSession"),
        decision => json!(decision),
    }
}

impl Shared {
    /// A request of the app-server.
    pub(super) async fn asked(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
    ) -> Result<Value, Error> {
        let turn = params["turnId"].as_str().unwrap_or_default();
        let item = params["itemId"].as_str().unwrap_or_default();
        match method {
            "item/commandExecution/requestApproval" => {
                self.known(turn, "approval").await?;
                let network = !params["networkApprovalContext"].is_null()
                    || params["proposedNetworkPolicyAmendments"]
                        .as_array()
                        .is_some_and(|it| !it.is_empty());
                // Codex asks about commands it finds dangerous even when
                // everything is allowed. What the network rules hold back is
                // the user's own choice.
                if !network && self.lock().events.has_full_access(turn) {
                    return Ok(json!({ "decision": "accept" }));
                }
                let request = params["approvalId"].as_str().unwrap_or(item);
                let prompt = approvals::command_prompt(params);
                self.approve(turn, "command", (item, request), prompt, params)
                    .await
            }
            "item/fileChange/requestApproval" => {
                self.known(turn, "file change approval").await?;
                let changes = self.lock().events.changes_of(turn, item);
                let prompt = approvals::change_prompt(params, &changes);
                self.approve(turn, "file-change", (item, item), prompt, params)
                    .await
            }
            "item/permissions/requestApproval" => {
                self.known(turn, "permissions approval").await?;
                let wanted = &params["permissions"];
                let kind = approvals::permissions_kind(wanted);
                let prompt = approvals::permissions_prompt(wanted);
                let decision = self
                    .decide(turn, kind, (item, item), prompt, params)
                    .await?;
                Ok(approvals::permissions_answer(decision, wanted))
            }
            "item/tool/requestUserInput" => {
                self.known(turn, "user input request").await?;
                let questions = params["questions"].as_array().cloned().unwrap_or_default();
                let (send, answer) = oneshot::channel();
                let id = self.show(Waiting::Questions(send), |state, now| {
                    state.events.ask_questions(turn, item, &questions, now)
                })?;
                let _registered = Registered(self, id);
                let answers = answer.await.map_err(|_| refuse("The session is closed."))?;
                Ok(json!({ "answers": approvals::answers(&answers, &questions) }))
            }
            "mcpServer/elicitation/request" => Ok(self.elicit(params).await),
            _ => Err(RequestError::method_not_found(method).into()),
        }
    }

    /// `awaitActiveTurn`: a request can come before the answer that names the
    /// turn.
    async fn known(&self, turn: &str, what: &str) -> Result<(), Error> {
        if self
            .until(TEN_SECONDS, |state| state.events.is_active(turn))
            .await
        {
            return Ok(());
        }
        Err(refuse(
            protocol(format!(
                "No active Codex turn context for {what} turn {turn}."
            ))
            .to_string(),
        ))
    }

    /// Asks, unless a person said yes for the rest of the session.
    async fn approve(
        self: &Arc<Self>,
        turn: &str,
        kind: &'static str,
        ids: (&str, &str),
        prompt: Option<String>,
        params: &Value,
    ) -> Result<Value, Error> {
        let thread = params["threadId"].as_str().unwrap_or_default();
        let mode = self.lock().events.runtime_mode(turn);
        let is_allowed = self
            .lock()
            .allowed
            .get(thread)
            .is_some_and(|(of, kinds)| Some(*of) == mode && kinds.contains(&kind));
        if is_allowed {
            return Ok(json!({ "decision": "acceptForSession" }));
        }
        let decision = self.decide(turn, kind, ids, prompt, params).await?;
        let for_session = matches!(
            decision,
            ProviderApprovalDecision::AcceptForSession | ProviderApprovalDecision::AcceptAlways
        );
        if let Some(mode) = mode.filter(|_| for_session) {
            let mut state = self.lock();
            let (of, kinds) = state
                .allowed
                .entry(thread.to_owned())
                .or_insert_with(|| (mode, Vec::new()));
            // Another turn may have changed the mode meanwhile.
            if *of == mode {
                kinds.push(kind);
            }
        }
        Ok(json!({ "decision": decision_text(decision) }))
    }

    async fn decide(
        self: &Arc<Self>,
        turn: &str,
        kind: &'static str,
        (item, request): (&str, &str),
        prompt: Option<String>,
        params: &Value,
    ) -> Result<ProviderApprovalDecision, Error> {
        let reason = params["reason"].as_str();
        let (send, answer) = oneshot::channel();
        let waiting = Waiting::Approval { kind, answer: send };
        let id = self.show(waiting, |state, now| {
            let ask = crate::events::Approval {
                item,
                request,
                kind,
                prompt,
                reason,
            };
            state.events.ask_approval(turn, ask, now)
        })?;
        let _registered = Registered(self, id);
        answer.await.map_err(|_| refuse("The session is closed."))
    }

    /// Registers who waits, then shows the card: an answer can only follow.
    fn show(
        self: &Arc<Self>,
        waiting: Waiting,
        card: impl FnOnce(
            &mut State,
            Timestamp,
        ) -> Result<(RuntimeRequestId, crate::events::Step), AdapterError>,
    ) -> Result<RuntimeRequestId, Error> {
        let mut shown = Err(refuse("The Codex turn ended"));
        self.update(|state, now| match card(state, now) {
            Ok((id, step)) => {
                state.requests.insert(id.clone(), waiting);
                shown = Ok(id);
                step
            }
            Err(error) => {
                shown = Err(refuse(error.to_string()));
                crate::events::Step::default()
            }
        });
        shown
    }

    /// An MCP server's question, which is also how Codex asks whether a tool
    /// of one may run. Only what full access answers is answered yet; `cancel`
    /// leaves no decision behind, unlike `decline`.
    async fn elicit(&self, params: &Value) -> Value {
        let answer = approvals::accepted_form(params);
        let turn = params["turnId"].as_str().map(str::to_owned);
        let turn = turn.or_else(|| {
            let thread = params["threadId"].as_str().unwrap_or_default();
            self.lock().events.active_turn_of(thread)
        });
        if let (Some(answer), Some(turn)) = (answer, turn)
            && self.known(&turn, "MCP request").await.is_ok()
            && self.lock().events.runtime_mode(&turn) == Some(RuntimeMode::FullAccess)
        {
            return answer;
        }
        let server = params["serverName"].as_str().unwrap_or_default();
        tracing::warn!(server, "Cancelled a request of an MCP server");
        json!({ "action": "cancel" })
    }

    /// `respondToRuntimeRequest`.
    pub(super) fn respond(&self, input: RequestResponse) -> Result<(), AdapterError> {
        let failed = |detail: String| AdapterError::RespondToRequest {
            driver: driver(),
            request: input.request_id.clone(),
            cause: Some(Arc::new(protocol(detail))),
        };
        let mut state = self.lock();
        let id = &input.request_id;
        match (state.requests.get(id), &input.decision, &input.answers) {
            (None, _, _) => Err(failed(format!("No pending Codex runtime request {id}."))),
            (Some(Waiting::Questions(_)), _, None) => Err(failed(format!(
                "Codex user input request {id} requires answers."
            ))),
            (Some(Waiting::Approval { kind, .. }), None, _) => Err(failed(format!(
                "Codex {kind} request {id} requires an approval decision."
            ))),
            _ => {
                // Whoever waits may be gone already.
                match (state.requests.remove(id), input.decision, input.answers) {
                    (Some(Waiting::Approval { answer, .. }), Some(decision), _) => {
                        let _ = answer.send(decision);
                    }
                    (Some(Waiting::Questions(answer)), _, answers) => {
                        let _ = answer.send(answers.unwrap_or(Value::Object(Map::new())));
                    }
                    _ => {}
                }
                Ok(())
            }
        }
    }
}
