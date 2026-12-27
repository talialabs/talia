//! What Codex asks while it works: approvals and questions.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value, json};
use talia_agent_names::{stored, stored_server};
use talia_codex_client::{Error, RequestError};
use talia_contracts::CodexMcpToolApproval;
use talia_model::*;
use talia_provider::{AdapterError, RequestResponse};
use tokio::sync::oneshot;

use super::{Shared, State, TEN_SECONDS};
use crate::adapter::{driver, protocol};
use crate::{approvals, elicitation};

/// Somebody waits for a person.
pub(super) enum Waiting {
    Approval {
        kind: &'static str,
        answer: oneshot::Sender<ProviderApprovalDecision>,
    },
    Questions(oneshot::Sender<Value>),
}

/// The kinds of request a person allowed. Whoever asks holds on to the one of
/// then: a late yes does not count once the mode was another.
pub(super) type Allowed = Arc<Mutex<Vec<&'static str>>>;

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
        let thread = params["threadId"].as_str().unwrap_or_default();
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
                let decision = self
                    .approve((thread, turn), "command", (item, request), prompt, params)
                    .await?;
                Ok(json!({ "decision": decision_text(decision) }))
            }
            "item/fileChange/requestApproval" => {
                self.known(turn, "file change approval").await?;
                let changes = self.lock().events.changes_of(turn, item);
                let prompt = approvals::change_prompt(params, &changes);
                let decision = self
                    .approve((thread, turn), "file-change", (item, item), prompt, params)
                    .await?;
                Ok(json!({ "decision": decision_text(decision) }))
            }
            "execCommandApproval" | "applyPatchApproval" => {
                self.asked_as_before(method, params).await
            }
            "item/permissions/requestApproval" => {
                self.known(turn, "permissions approval").await?;
                let wanted = approvals::known_permissions(&params["permissions"]);
                let wanted = &wanted.ok_or_else(|| {
                    refuse("The permissions that are asked for are not known here.")
                })?;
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
            "mcpServer/elicitation/request" => self.elicit(params).await,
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
        (thread, turn): (&str, &str),
        kind: &'static str,
        ids: (&str, &str),
        prompt: Option<String>,
        params: &Value,
    ) -> Result<ProviderApprovalDecision, Error> {
        let allowed = self.allowed(thread, turn);
        let kinds = || allowed.lock().unwrap_or_else(PoisonError::into_inner);
        if kinds().contains(&kind) {
            return Ok(ProviderApprovalDecision::AcceptForSession);
        }
        let decision = self.decide(turn, kind, ids, prompt, params).await?;
        let for_session = matches!(
            decision,
            ProviderApprovalDecision::AcceptForSession | ProviderApprovalDecision::AcceptAlways
        );
        if for_session {
            kinds().push(kind);
        }
        Ok(decision)
    }

    /// `sessionAllowance`.
    fn allowed(&self, thread: &str, turn: &str) -> Allowed {
        let mut state = self.lock();
        let Some(mode) = state.events.runtime_mode(turn) else {
            return Allowed::default();
        };
        let allowed = state.allowed.entry(thread.to_owned());
        let (of, kinds) = allowed.or_insert_with(|| (mode, Allowed::default()));
        match *of == mode {
            true => Arc::clone(kinds),
            false => Allowed::default(),
        }
    }

    /// The approvals of the older protocol, which name the thread only.
    async fn asked_as_before(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
    ) -> Result<Value, Error> {
        let thread = params["conversationId"].as_str().unwrap_or_default();
        let is_command = method == "execCommandApproval";
        let Some(turn) = self.lock().events.active_turn_of(thread) else {
            let what = if is_command { "exec" } else { "apply patch" };
            let detail =
                format!("No active Codex turn context for {what} approval thread {thread}.");
            return Err(refuse(protocol(detail).to_string()));
        };
        let call = params["callId"].as_str().unwrap_or_default();
        let (kind, request, prompt) = if is_command {
            let request = params["approvalId"].as_str().unwrap_or(call);
            let words = params["command"].as_array().into_iter().flatten();
            let words: Vec<_> = words.filter_map(Value::as_str).collect();
            let command = json!({ "command": words.join(" "), "cwd": params["cwd"] });
            ("command", request, approvals::command_prompt(&command))
        } else {
            let prompt = approvals::change_prompt(params, &params["fileChanges"]);
            ("file-change", call, prompt)
        };
        let asked = self.approve((thread, &turn), kind, (call, request), prompt, params);
        let decision = match asked.await? {
            ProviderApprovalDecision::Accept => json!("approved"),
            ProviderApprovalDecision::AcceptForSession | ProviderApprovalDecision::AcceptAlways => {
                json!("approved_for_session")
            }
            ProviderApprovalDecision::Decline => {
                json!({ "denied": { "rejection": "User declined the request." } })
            }
            ProviderApprovalDecision::Cancel => json!("abort"),
        };
        Ok(json!({ "decision": decision }))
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
        self.choose(turn, kind, (item, request), prompt, reason, Value::Null)
            .await
    }

    /// Shows a card and waits for its answer. `more` is what only some cards
    /// have: whose question it is, and buttons of their own.
    async fn choose(
        self: &Arc<Self>,
        turn: &str,
        kind: &'static str,
        (item, request): (&str, &str),
        prompt: Option<String>,
        reason: Option<&str>,
        more: Value,
    ) -> Result<ProviderApprovalDecision, Error> {
        let (send, answer) = oneshot::channel();
        let waiting = Waiting::Approval { kind, answer: send };
        let id = self.show(waiting, |state, now| {
            let ask = crate::events::Approval {
                item,
                request,
                kind,
                prompt,
                reason,
                more,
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
    /// of one may run.
    async fn elicit(self: &Arc<Self>, params: &Value) -> Result<Value, Error> {
        let cancelled = || json!({ "action": "cancel" });
        let params = &elicitation::read(params.clone());
        let server = params["serverName"].as_str().unwrap_or_default();
        let yes = elicitation::response(params, ProviderApprovalDecision::Accept);
        if !elicitation::is_accepted(&yes) {
            tracing::warn!(
                server,
                "Cancelled a question of an MCP server that needs a form"
            );
            return Ok(cancelled());
        }
        let thread = params["threadId"].as_str().unwrap_or_default();
        let named = params["turnId"].as_str();
        let turn = |state: &State| match named {
            Some(turn) => state.events.is_active(turn).then(|| turn.to_owned()),
            None => state.events.active_turn_of(thread),
        };
        self.until(TEN_SECONDS, |state| turn(state).is_some()).await;
        let Some(turn) = turn(&self.lock()) else {
            tracing::warn!(
                server,
                "Cancelled a question of an MCP server outside of a turn"
            );
            return Ok(cancelled());
        };
        // Talia's own tools leave what they ask with the thread's MCP session
        // while they wait. A request is talia's when it is one of those,
        // whatever a server calls itself.
        let message = params["message"].as_str().unwrap_or_default();
        let approvals = &self.adapter.host.mcp.approvals;
        let app_thread = self.lock().events.thread_of(&turn);
        let own = app_thread
            .filter(|_| elicitation::is_own(server))
            .and_then(|thread| {
                let request = approvals.find(&thread, message)?;
                Some((thread, request))
            });
        // Talia asks only when a person has to answer, so its own request is
        // never answered here: a turn's runtime mode alone does not say the
        // thread is in full access.
        // Only the mode counts here, not what narrows it, as upstream does.
        if own.is_none() && self.lock().events.runtime_mode(&turn) == Some(RuntimeMode::FullAccess)
        {
            return Ok(yes);
        }
        let kept = match own {
            Some(_) => None,
            None => self.kept_approval(&turn, thread, server, params),
        };
        let settings = self.adapter.host.settings.as_ref();
        if let (Some(kept), Some(settings)) = (&kept, settings)
            && settings.current().codex_mcp_tool_approvals.contains(kept)
        {
            return Ok(yes);
        }
        let native = elicitation::native_id(params);
        let (app, options) = elicitation::describe(params);
        let options = elicitation::buttons(options, server, kept.is_some());
        let prompt = params["message"].as_str().map(str::to_owned);
        // Talia asking is the app itself: there is no other app to name.
        let more = match own.as_ref().map(|(_, own)| &own.push_hooks) {
            None => json!({ "appName": app, "options": options }),
            Some(Some(hooks)) => json!({ "pushHooks": hooks, "options": options }),
            Some(None) => json!({ "options": options }),
        };
        let decision = self
            .choose(
                &turn,
                "mcp-elicitation",
                (&native, &native),
                prompt,
                None,
                more,
            )
            .await?;
        // The app's own servers are not in Codex's configuration, where it
        // would keep a lasting yes: the project's settings have it.
        let lasting =
            decision == ProviderApprovalDecision::AcceptAlways && elicitation::is_own(server);
        let response = if lasting {
            yes
        } else {
            elicitation::response(params, decision)
        };
        // The person's answer in the app is what talia's own tool goes by, so
        // it is left with the request before Codex carries a reply back.
        if let Some((thread, own)) = &own {
            approvals.answer(thread, own, response["action"] == "accept");
        }
        if let (true, Some(kept)) = (lasting, kept) {
            self.keep_approval(&turn, &kept, &native).await;
        }
        Ok(response)
    }

    /// What a lasting yes to one of the app's own tools is kept as.
    fn kept_approval(
        &self,
        turn: &str,
        thread: &str,
        server: &str,
        params: &Value,
    ) -> Option<CodexMcpToolApproval> {
        let tool = elicitation::lasting_tool(params)?;
        let state = self.lock();
        let own = state.loads.get(thread).and_then(|load| load.own);
        // Kept under the names of the wire, which older versions wrote too.
        let is_ours = own.is_some_and(|own| own.has(server));
        let (server, tool) = (stored_server(server), stored(tool));
        let is_ours = is_ours && talia_claude_events::shared::is_own_tool(server, tool);
        let project = state.events.project_of(turn).filter(|_| is_ours)?;
        serde_json::from_value(json!({
            "projectId": project,
            "instanceId": self.adapter.id,
            "server": server,
            "tool": tool,
        }))
        .ok()
    }

    async fn keep_approval(
        self: &Arc<Self>,
        turn: &str,
        kept: &CodexMcpToolApproval,
        native: &str,
    ) {
        let writer = self.adapter.host.settings_writer.as_ref();
        let written = match writer {
            Some(writer) => writer
                .update(json!({ "rememberCodexMcpToolApproval": kept }))
                .await
                .map(drop),
            None => Err(talia_kernel::cause(std::io::Error::other(
                "nothing keeps settings here",
            ))),
        };
        if let Err(error) = written {
            tracing::warn!(%error, "an approval was not kept");
            let tool = &kept.tool;
            let text = format!(
                "Approved {tool} for this call only. T3 Code couldn't save the project approval and will ask again next time."
            );
            let key = format!("mcp-approval-save-failed:{native}");
            self.update(|state, now| {
                state
                    .events
                    .warn(turn, &key, "Tool approval not saved", &text, now)
            });
        }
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
