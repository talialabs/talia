//! Asking the person behind the calling client to approve something, by MCP
//! elicitation (`McpClientInput.ts`).
//!
//! A client with a session is asked over the stream of its own call, which
//! waits for the answer. A client without one is asked by the call's answer and
//! calls again with the person's reply. A question that ends without an answer
//! is not an approval.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use talia_contracts::ProviderApprovalPushHooks;
use talia_model::{ProviderInstanceId, ThreadId};
use talia_prims::UuidSource;
use talia_provider::{ApprovalRequest, ApprovalRequests};
use tokio::sync::{mpsc, oneshot};

use crate::credentials::Credentials;

const ELICITATION: &str = "elicitation/create";
/// Between the state of a request and the id of its record.
const RECORD: &str = " request=";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Approval {
    Accepted,
    Declined,
    /// The client replied that the person accepted, and the app, which showed
    /// the request to the person itself, has no approval from them for it.
    Unconfirmed,
    /// The request goes out with this call's answer: the handler ends now and
    /// runs again when the client calls back.
    Asked,
    /// This client cannot put anything to a person.
    Unavailable,
}

/// A question on its way to a client with a session.
pub(crate) struct Ask {
    /// The parameters of `elicitation/create`.
    pub params: Value,
    /// Takes the client's JSON-RPC response.
    pub reply: oneshot::Sender<Value>,
}

/// What is being approved.
pub(crate) struct Question {
    pub key: &'static str,
    /// An answer counts only for the state it was given for.
    pub state: String,
    pub message: String,
    pub push_hooks: Option<ProviderApprovalPushHooks>,
}

/// The calling thread and where its requests are kept.
#[derive(Clone)]
pub(crate) struct Requests {
    pub credentials: Arc<Credentials>,
    pub thread: ThreadId,
    pub instance: ProviderInstanceId,
    pub ids: Arc<dyn UuidSource>,
}

enum Client {
    Session(mpsc::UnboundedSender<Ask>),
    Sessionless {
        takes_forms: bool,
        /// `inputResponses` and `requestState` of this call.
        responses: Value,
        state: Option<String>,
        /// The `inputRequests` and `requestState` to answer with.
        asked: Mutex<Option<(Value, String)>>,
    },
}

/// Where one request leaves its questions for the client.
pub(crate) struct ClientInput {
    client: Client,
    requests: Option<Requests>,
}

impl std::fmt::Debug for ClientInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientInput").finish_non_exhaustive()
    }
}

/// Forgets a request when the call that waits for it ends, however it ends.
struct Forgotten<'a>(&'a ClientInput, Option<String>);

impl Drop for Forgotten<'_> {
    fn drop(&mut self) {
        self.0.forget(self.1.as_deref());
    }
}

/// `(state, id)` of a `requestState` that was sent out.
fn sent_state(request_state: &str) -> (&str, Option<&str>) {
    let is_id = |id: &str| {
        let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) || byte == b'-';
        id.len() == 36 && id.bytes().all(hex)
    };
    match request_state.rsplit_once(RECORD) {
        Some((state, id)) if is_id(id) => (state, Some(id)),
        _ => (request_state, None),
    }
}

impl ClientInput {
    pub(crate) fn session(ask: mpsc::UnboundedSender<Ask>, requests: Option<Requests>) -> Self {
        Self {
            client: Client::Session(ask),
            requests,
        }
    }

    pub(crate) fn sessionless(
        takes_forms: bool,
        params: &Value,
        requests: Option<Requests>,
    ) -> Self {
        Self {
            client: Client::Sessionless {
                takes_forms,
                responses: params["inputResponses"].clone(),
                state: params["requestState"].as_str().map(str::to_owned),
                asked: Mutex::default(),
            },
            requests,
        }
    }

    fn approvals(&self) -> Option<(&ApprovalRequests, &Requests)> {
        let requests = self.requests.as_ref()?;
        Some((requests.credentials.approvals(), requests))
    }

    /// Whether the app itself shows a question to the person, so that no other
    /// answer than theirs counts.
    pub(crate) fn is_shown(&self) -> bool {
        self.approvals()
            .is_some_and(|(approvals, requests)| approvals.is_shown_by(&requests.instance))
    }

    fn record(&self, question: &Question) -> Option<String> {
        let (approvals, requests) = self.approvals()?;
        let id = requests.ids.v4();
        let request = ApprovalRequest {
            message: question.message.clone(),
            push_hooks: question.push_hooks.clone(),
            state: question.state.clone(),
        };
        approvals.record(&requests.thread, id.clone(), request);
        Some(id)
    }

    fn forget(&self, id: Option<&str>) {
        if let (Some((approvals, requests)), Some(id)) = (self.approvals(), id) {
            approvals.take(&requests.thread, id);
        }
    }

    /// Ends the request `id` and reads the client's "accept" for it. Where the
    /// thread's adapter shows these requests, only the person's answer in the
    /// app, for this request and `state`, is an approval, and a request that is
    /// gone has none. Any other client's reply is all there is.
    fn accepted(&self, id: Option<&str>, state: Option<&str>) -> Approval {
        let Some((approvals, requests)) = self.approvals() else {
            return Approval::Accepted;
        };
        let request = id.and_then(|id| approvals.take(&requests.thread, id));
        if !approvals.is_shown_by(&requests.instance) {
            return Approval::Accepted;
        }
        let approved = request.is_some_and(|kept| {
            kept.approved == Some(true) && state.is_none_or(|state| kept.request.state == state)
        });
        match approved {
            true => Approval::Accepted,
            false => Approval::Unconfirmed,
        }
    }

    /// The reply this call brings to `key`, with the state of the request it
    /// answers: what a client without a session sends when it calls again. It
    /// is read once: the request it answers waits no longer.
    pub(crate) fn answered(&self, key: &str) -> Option<(String, Approval)> {
        let Client::Sessionless {
            responses, state, ..
        } = &self.client
        else {
            return None;
        };
        let (state, id) = sent_state(state.as_deref()?);
        let action = responses.get(key)?["action"].as_str();
        let answer = match action {
            Some("accept") => self.accepted(id, Some(state)),
            _ => {
                self.forget(id);
                Approval::Declined
            }
        };
        Some((state.to_owned(), answer))
    }

    /// Asks the person to approve `question`.
    pub(crate) async fn ask(&self, question: Question) -> Approval {
        let params = json!({
            "message": question.message,
            "requestedSchema": { "type": "object", "properties": {} },
        });
        match &self.client {
            Client::Session(ask) => {
                let recorded = self.record(&question);
                let _forgotten = Forgotten(self, recorded.clone());
                let (reply, replied) = oneshot::channel();
                if ask.send(Ask { params, reply }).is_err() {
                    return Approval::Declined;
                }
                // Anything but "accept", an error or no reply at all is no.
                match replied.await {
                    Ok(response) if response["result"]["action"] == "accept" => {
                        self.accepted(recorded.as_deref(), None)
                    }
                    _ => Approval::Declined,
                }
            }
            Client::Sessionless {
                takes_forms: false, ..
            } => Approval::Unavailable,
            Client::Sessionless {
                responses,
                state,
                asked,
                ..
            } => {
                let sent = state.as_deref().map(sent_state);
                let id = sent.and_then(|(_, id)| id);
                let same = sent.is_some_and(|(state, _)| state == question.state);
                if same && let Some(answer) = responses.get(question.key) {
                    if answer["action"] == "accept" {
                        return self.accepted(id, Some(&question.state));
                    }
                    self.forget(id);
                    return Approval::Declined;
                }
                self.forget(id);
                let state = match self.record(&question) {
                    Some(id) => format!("{}{RECORD}{id}", question.state),
                    None => question.state,
                };
                let mut form = json!({ "mode": "form" });
                for (key, value) in params.as_object().into_iter().flatten() {
                    form[key.as_str()] = value.clone();
                }
                let request = json!({ "method": ELICITATION, "params": form });
                let mut requests = serde_json::Map::new();
                requests.insert(question.key.to_owned(), request);
                *lock(asked) = Some((requests.into(), state));
                Approval::Asked
            }
        }
    }

    /// What the call is answered with instead of its result, when its tool
    /// asked for input.
    pub(crate) fn take_asked(&self) -> Option<(Value, String)> {
        match &self.client {
            Client::Session(_) => None,
            Client::Sessionless { asked, .. } => lock(asked).take(),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The `elicitation/create` request a server sends to a client with a session.
pub(crate) fn request(id: u64, params: &Value) -> String {
    talia_json::stringify(&json!({
        "jsonrpc": "2.0",
        "method": ELICITATION,
        "params": params,
        "id": id,
    }))
}

/// Takes back a question that nobody will read the answer to.
pub(crate) fn withdrawn(id: u64) -> String {
    talia_json::stringify(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": { "requestId": id },
    }))
}
